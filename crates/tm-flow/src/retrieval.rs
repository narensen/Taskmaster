//! Advanced one-shot retrieval operations over `.flow`:
//!
//! - [`smart_context`]: token-budgeted focus slice + callers + callees + types + tests
//!   with exact naive-vs-delivered token reduction stats.
//! - [`blast_radius`]: reverse transitive impact analysis, entrypoints, unit blast radius,
//!   and impacted test selection.
//! - [`trace_taint`]: lightweight static source-to-sink dataflow risk tracing across call chains.
//! - Multi-repo / workspace federation across multiple indexed trees.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::model::{Confidence, Edge, EdgeKind, Node, NodeKind};
use crate::query::{FlowQuery, MAX_HOPS, MAX_QUERY_NODES, read_node_source_slice};
use crate::search::{SearchHit, hybrid_search};
use crate::store::FlowDb;
use crate::update::build;

pub const DEFAULT_SMART_CONTEXT_BUDGET: usize = 4_800;
pub const MAX_SMART_CONTEXT_BUDGET: usize = 24_000;

const TAINT_SOURCES: &[&str] = &[
    "req.",
    "request.",
    "body",
    "query",
    "params",
    "headers",
    "cookies",
    "argv",
    "stdin",
    "read_line",
    "env::var",
    "os.environ",
    "form",
    "upload",
    "raw_input",
    "user_input",
];

const TAINT_SINKS: &[(&str, &str)] = &[
    ("command_exec", "Command::new"),
    ("command_exec", "subprocess"),
    ("command_exec", "os.system"),
    ("command_exec", "exec("),
    ("command_exec", "execSync("),
    ("command_exec", "spawn("),
    ("code_eval", "eval("),
    ("code_eval", "new Function("),
    ("sql_raw", ".execute("),
    ("sql_raw", "queryRaw"),
    ("sql_raw", "raw_query"),
    ("xss_dom", "innerHTML"),
    ("xss_dom", "dangerouslySetInnerHTML"),
    ("fs_write", "fs::write"),
    ("fs_write", "writeFile"),
    ("fs_write", "fs::remove"),
];

const SANITIZERS: &[&str] = &[
    "sanitize",
    "escape",
    "validate",
    "allowlist",
    "whitelist",
    "canonicalize",
    "valid_key",
    "redact",
    "parse::<",
    "parameterized",
    "prepared",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextRelation {
    pub relation: String,
    pub edge_kind: EdgeKind,
    pub conf: Confidence,
    pub node: Node,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SmartContextSlice {
    pub node: Node,
    pub span: [u32; 2],
    pub code: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenSavings {
    pub delivered_chars: usize,
    pub delivered_tokens_est: usize,
    pub naive_chars: usize,
    pub naive_tokens_est: usize,
    pub saved_pct: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SmartContextResult {
    pub query: String,
    pub budget_chars: usize,
    pub focus: Vec<SmartContextSlice>,
    pub relations: Vec<ContextRelation>,
    pub affected_tests: Vec<Node>,
    pub federated_matches: Vec<FederatedHit>,
    pub omitted: usize,
    pub stats: TokenSavings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FederatedHit {
    pub workspace: String,
    pub hit: SearchHit,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImpactedNode {
    pub depth: usize,
    pub via: EdgeKind,
    pub node: Node,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImpactResult {
    pub target: String,
    pub roots: Vec<Node>,
    pub depth: usize,
    pub risk: String,
    pub impacted: Vec<ImpactedNode>,
    pub entrypoints: Vec<Node>,
    pub affected_tests: Vec<Node>,
    pub impacted_units: Vec<String>,
    pub impacted_files: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaintFinding {
    pub sink_kind: String,
    pub source_hint: String,
    pub sink_hint: String,
    pub sanitized: bool,
    pub path: Vec<Node>,
    pub evidence: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaintResult {
    pub target: Option<String>,
    pub findings: Vec<TaintFinding>,
    pub scanned_nodes: usize,
}

/// Assemble a one-shot, token-budgeted context packet around a node id or natural-language query.
pub fn smart_context(
    tree: &Path,
    query_or_id: &str,
    budget_chars: usize,
    depth: usize,
    include_tests: bool,
    workspaces: &[PathBuf],
) -> anyhow::Result<(SmartContextResult, String)> {
    let q = FlowQuery::open(tree)?;
    let all_nodes = q.db.all_nodes()?;
    let all_edges = q.db.all_edges()?;
    let mut loaded_extra: Vec<(String, Vec<Node>, Vec<Edge>)> = Vec::with_capacity(workspaces.len());
    for ws in workspaces {
        let label = ws
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace")
            .to_string();
        if !ws.join(crate::model::FLOW_DIR).is_dir() {
            let _ = build(ws);
        }
        if let Ok(db) = FlowDb::open_or_rebuild(ws)
            && let (Ok(nodes), Ok(edges)) = (db.all_nodes(), db.all_edges())
        {
            loaded_extra.push((label, nodes, edges));
        }
    }
    let refs: Vec<(&str, &[Node], &[Edge])> = loaded_extra
        .iter()
        .map(|(l, n, e)| (l.as_str(), n.as_slice(), e.as_slice()))
        .collect();
    smart_context_with_graph(
        tree,
        &all_nodes,
        &all_edges,
        query_or_id,
        budget_chars,
        depth,
        include_tests,
        &refs,
    )
}

/// Execute `smart_context` directly against preloaded in-memory nodes and edges.
#[allow(clippy::too_many_arguments)]
pub fn smart_context_with_graph(
    tree: &Path,
    all_nodes: &[Node],
    all_edges: &[Edge],
    query_or_id: &str,
    budget_chars: usize,
    depth: usize,
    include_tests: bool,
    extra_workspaces: &[(&str, &[Node], &[Edge])],
) -> anyhow::Result<(SmartContextResult, String)> {
    smart_context_with_options(
        tree,
        all_nodes,
        all_edges,
        query_or_id,
        budget_chars,
        depth,
        include_tests,
        false,
        extra_workspaces,
    )
}

/// Execute `smart_context` with optional `signatures_only` compact skeleton mode.
#[allow(clippy::too_many_arguments)]
pub fn smart_context_with_options(
    tree: &Path,
    all_nodes: &[Node],
    all_edges: &[Edge],
    query_or_id: &str,
    budget_chars: usize,
    depth: usize,
    include_tests: bool,
    signatures_only: bool,
    extra_workspaces: &[(&str, &[Node], &[Edge])],
) -> anyhow::Result<(SmartContextResult, String)> {
    let budget = budget_chars.clamp(600, MAX_SMART_CONTEXT_BUDGET);
    let max_hops = depth.clamp(1, MAX_HOPS);

    // 1. Identify focus nodes (exact id -> top hybrid hits).
    let mut focus_nodes: Vec<Node> = Vec::new();
    let mut focus_ids: BTreeSet<String> = BTreeSet::new();
    let trimmed = query_or_id.trim();
    if let Some(exact) = all_nodes.iter().find(|n| n.id == trimmed) {
        focus_ids.insert(exact.id.clone());
        focus_nodes.push(exact.clone());
    } else {
        let search = hybrid_search(all_nodes, all_edges, trimmed, 6, false);
        let top_score = search.hits.first().map(|h| h.score).unwrap_or(0.0);
        let top_exact = search.hits.first().map(|h| h.exact_bonus).unwrap_or(0.0);
        let top_is_container = search
            .hits
            .first()
            .is_some_and(|h| matches!(h.node.kind, NodeKind::Class | NodeKind::Type | NodeKind::Contract));
        for (idx, hit) in search.hits.into_iter().enumerate() {
            let keep = idx == 0
                || (idx == 1
                    && (hit.score >= top_score * 0.55 || top_is_container)
                    && !(top_exact >= 6.0 && hit.exact_bonus == 0.0))
                || (idx == 2 && hit.exact_bonus >= 6.0);
            if keep && focus_ids.insert(hit.node.id.clone()) {
                focus_nodes.push(hit.node);
            }
        }
    }

    // 2. Gather multi-hop structural relations around focus nodes.
    let node_by_id: HashMap<&str, &Node> = all_nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut outgoing_map: HashMap<&str, Vec<&Edge>> = HashMap::new();
    let mut incoming_map: HashMap<&str, Vec<&Edge>> = HashMap::new();
    for e in all_edges {
        outgoing_map.entry(e.from.as_str()).or_default().push(e);
        incoming_map.entry(e.to.as_str()).or_default().push(e);
    }

    let mut relations: Vec<ContextRelation> = Vec::new();
    let mut rel_seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut tests_map: BTreeMap<String, Node> = BTreeMap::new();
    let mut referenced_paths: BTreeSet<String> = BTreeSet::new();
    let mut focus_paths: BTreeSet<String> = BTreeSet::new();

    for fn_node in &focus_nodes {
        if !fn_node.path.is_empty() {
            referenced_paths.insert(fn_node.path.clone());
            focus_paths.insert(fn_node.path.clone());
        }
    }

    let mut frontier: VecDeque<(String, usize)> = focus_nodes.iter().map(|n| (n.id.clone(), 0)).collect();
    let mut visited: BTreeSet<String> = focus_ids.clone();

    while let Some((cur, d)) = frontier.pop_front() {
        if d >= max_hops {
            continue;
        }
        if let Some(outs) = outgoing_map.get(cur.as_str()) {
            for e in outs {
                if let Some(&peer) = node_by_id.get(e.to.as_str()) {
                    if peer.kind == NodeKind::Unit {
                        continue;
                    }
                    if include_tests && tm_core::is_test_path(&peer.path) {
                        if !focus_ids.contains(&peer.id) {
                            tests_map.insert(peer.id.clone(), peer.clone());
                        }
                    } else if peer.kind == NodeKind::File && focus_paths.contains(&peer.path) {
                        // Skip self-containing file nodes in Imports/ImportedBy noise.
                    } else if !focus_ids.contains(&peer.id) && rel_seen.insert(("out".into(), peer.id.clone())) {
                        relations.push(ContextRelation {
                            relation: outgoing_label(e.kind).into(),
                            edge_kind: e.kind,
                            conf: e.conf,
                            node: peer.clone(),
                        });
                        if !peer.path.is_empty() {
                            referenced_paths.insert(peer.path.clone());
                        }
                    }
                    if visited.insert(peer.id.clone()) {
                        frontier.push_back((peer.id.clone(), d + 1));
                    }
                }
            }
        }
        if let Some(ins) = incoming_map.get(cur.as_str()) {
            for e in ins {
                if let Some(&peer) = node_by_id.get(e.from.as_str()) {
                    if peer.kind == NodeKind::Unit {
                        continue;
                    }
                    if include_tests && (e.kind == EdgeKind::Tests || tm_core::is_test_path(&peer.path)) {
                        if !focus_ids.contains(&peer.id) {
                            tests_map.insert(peer.id.clone(), peer.clone());
                        }
                    } else if peer.kind == NodeKind::File && focus_paths.contains(&peer.path) {
                        // Skip self-containing file nodes in Imports/ImportedBy noise.
                    } else if !focus_ids.contains(&peer.id) && rel_seen.insert(("in".into(), peer.id.clone())) {
                        relations.push(ContextRelation {
                            relation: incoming_label(e.kind).into(),
                            edge_kind: e.kind,
                            conf: e.conf,
                            node: peer.clone(),
                        });
                        if !peer.path.is_empty() {
                            referenced_paths.insert(peer.path.clone());
                        }
                    }
                    if visited.insert(peer.id.clone()) {
                        frontier.push_back((peer.id.clone(), d + 1));
                    }
                }
            }
        }
    }

    // Rank relations by edge confidence + architectural value (Types/Contracts/Callees/Callers).
    relations.sort_by(|a, b| {
        rel_priority(b)
            .cmp(&rel_priority(a))
            .then_with(|| a.node.path.cmp(&b.node.path))
            .then_with(|| a.node.span.cmp(&b.node.span))
    });

    // 3. Multi-repo federated matches if extra workspaces were provided.
    let mut federated_matches = Vec::new();
    for (label, nodes, edges) in extra_workspaces {
        for hit in hybrid_search(nodes, edges, trimmed, 3, false).hits {
            federated_matches.push(FederatedHit {
                workspace: (*label).to_string(),
                hit,
            });
        }
    }

    // 4. Read exact source slices for focus nodes, fitting strictly inside `budget`.
    let mut focus_slices: Vec<SmartContextSlice> = Vec::new();
    let source_budget = (budget * 65) / 100;
    let mut used_source = 0usize;
    for node in &focus_nodes {
        let remaining = source_budget.saturating_sub(used_source);
        if remaining < 80 {
            break;
        }
        if signatures_only {
            let sig = if node.sig.is_empty() {
                node.name.clone()
            } else {
                node.sig.clone()
            };
            let (code, truncated) = clip_with_ellipses(&sig, remaining);
            used_source += code.len();
            focus_slices.push(SmartContextSlice {
                node: node.clone(),
                span: [node.span[0], node.span[1]],
                code,
                truncated,
            });
            continue;
        }
        let Ok(slice) = read_node_source_slice(tree, node) else { continue };
        let (code, truncated) = clip_with_ellipses(&slice.code, remaining);
        used_source += code.len();
        focus_slices.push(SmartContextSlice {
            node: node.clone(),
            span: slice.span,
            code,
            truncated: slice.truncated || truncated,
        });
    }

    // Calculate naive bytes: full files that a standard agent would have had to read.
    let mut naive_chars = 0usize;
    for rel in &referenced_paths {
        if let Ok(meta) = std::fs::metadata(tree.join(rel)) {
            naive_chars += meta.len() as usize;
        }
    }
    if naive_chars == 0 {
        naive_chars = focus_slices.iter().map(|s| s.code.len() * 6).sum::<usize>().max(budget);
    }

    let affected_tests: Vec<Node> = tests_map.into_values().take(8).collect();
    let mut kept_relations: Vec<ContextRelation> = Vec::new();
    let mut omitted = 0usize;

    // Render compact formatted output inside `budget`.
    let mut text = String::new();
    let _ = writeln!(text, "# smart_context `{trimmed}` (focus: {} node(s))", focus_slices.len());

    if focus_slices.is_empty() {
        let _ = writeln!(text, "No matching symbols indexed for `{trimmed}`.");
    } else {
        for s in &focus_slices {
            let owner_tag = s
                .node
                .owner
                .as_deref()
                .map(|o| format!("|owner:{o}"))
                .unwrap_or_default();
            let header = format!(
                "\n## {} [{}{owner_tag}] ({}:{}-{})\n",
                s.node.id,
                s.node.kind.as_str(),
                s.node.path,
                s.span[0],
                s.span[1]
            );
            text.push_str(&header);
            if let Some(doc) = &s.node.doc {
                let _ = writeln!(text, "// {doc}");
            }
            text.push_str(&s.code);
            if !s.code.ends_with('\n') {
                text.push('\n');
            }
        }
    }

    if !relations.is_empty() {
        let rel_header = "\n## Connected graph symbols\n";
        if text.len() + rel_header.len() < budget {
            text.push_str(rel_header);
        }
        for rel in relations {
            let sig = if rel.node.sig.is_empty() {
                rel.node.name.as_str()
            } else {
                rel.node.sig.as_str()
            };
            let line = format!(
                "- [{}] {} ({}:{}) :: {}\n",
                rel.relation,
                rel.node.id,
                rel.node.path,
                rel.node.span[0],
                sig
            );
            if text.len() + line.len() + 180 > budget {
                omitted += 1;
            } else {
                text.push_str(&line);
                kept_relations.push(rel);
            }
        }
    }

    if !affected_tests.is_empty() && text.len() + 140 < budget {
        text.push_str("\n## Related tests\n");
        for t in &affected_tests {
            let line = format!("- {} ({}:{})\n", t.id, t.path, t.span[0]);
            if text.len() + line.len() + 100 > budget {
                omitted += 1;
                break;
            }
            text.push_str(&line);
        }
    }

    if !federated_matches.is_empty() && text.len() + 140 < budget {
        text.push_str("\n## Cross-workspace matches\n");
        for f in &federated_matches {
            let line = format!(
                "- [{}] {} ({}:{}) :: {}\n",
                f.workspace, f.hit.node.id, f.hit.node.path, f.hit.node.span[0], f.hit.node.sig
            );
            if text.len() + line.len() + 100 > budget {
                omitted += 1;
                break;
            }
            text.push_str(&line);
        }
    }

    let delivered_chars = text.len();
    let naive_chars = naive_chars.max(delivered_chars);
    let saved_pct = if naive_chars > 0 {
        ((naive_chars.saturating_sub(delivered_chars) as f64) / (naive_chars as f64)) * 100.0
    } else {
        0.0
    };
    let stats = TokenSavings {
        delivered_chars,
        delivered_tokens_est: delivered_chars.div_ceil(4),
        naive_chars,
        naive_tokens_est: naive_chars.div_ceil(4),
        saved_pct: (saved_pct * 10.0).round() / 10.0,
    };
    let _ = writeln!(
        text,
        "\n-- tokens: ~{} (vs ~{} full files; {:.1}% saved, {} omitted)",
        stats.delivered_tokens_est, stats.naive_tokens_est, stats.saved_pct, omitted
    );

    Ok((
        SmartContextResult {
            query: trimmed.to_string(),
            budget_chars: budget,
            focus: focus_slices,
            relations: kept_relations,
            affected_tests,
            federated_matches,
            omitted,
            stats,
        },
        text,
    ))
}

/// Search across multiple repositories/workspaces in one ranked list.
pub fn federated_search(
    roots: &[PathBuf],
    query: &str,
    limit: usize,
) -> anyhow::Result<(Vec<FederatedHit>, String)> {
    let cap = limit.clamp(1, MAX_QUERY_NODES);
    let mut loaded: Vec<(String, Vec<Node>, Vec<Edge>)> = Vec::with_capacity(roots.len());
    for root in roots {
        let label = root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace")
            .to_string();
        if !root.join(crate::model::FLOW_DIR).is_dir() {
            build(root).with_context(|| format!("failed to build .flow in {}", root.display()))?;
        }
        let db = FlowDb::open_or_rebuild(root)?;
        loaded.push((label, db.all_nodes()?, db.all_edges()?));
    }
    let refs: Vec<(&str, &[Node], &[Edge])> = loaded
        .iter()
        .map(|(l, n, e)| (l.as_str(), n.as_slice(), e.as_slice()))
        .collect();
    federated_search_graphs(&refs, query, cap)
}

/// Federated search directly over preloaded in-memory workspace graphs.
pub fn federated_search_graphs(
    workspaces: &[(&str, &[Node], &[Edge])],
    query: &str,
    limit: usize,
) -> anyhow::Result<(Vec<FederatedHit>, String)> {
    let cap = limit.clamp(1, MAX_QUERY_NODES);
    let mut combined = Vec::new();
    for (label, nodes, edges) in workspaces {
        for hit in hybrid_search(nodes, edges, query, cap, false).hits {
            combined.push(FederatedHit {
                workspace: (*label).to_string(),
                hit,
            });
        }
    }
    combined.sort_by(|a, b| b.hit.score.total_cmp(&a.hit.score));
    combined.truncate(cap);

    let mut text = if combined.is_empty() {
        format!("No matches for `{query}` across {} workspace(s).", workspaces.len())
    } else {
        format!("search `{query}` ({} hit(s)):\n", combined.len())
    };
    for item in &combined {
        let n = &item.hit.node;
        let ws_prefix = if workspaces.len() > 1 {
            format!("[{}] ", item.workspace)
        } else {
            String::new()
        };
        let _ = writeln!(
            text,
            "- {ws_prefix}{} [{}|score:{:.2}] {}:{} :: {}",
            n.id,
            n.kind.as_str(),
            item.hit.score,
            n.path,
            n.span[0],
            n.sig
        );
    }
    Ok((combined, text))
}

/// Compute transitive reverse blast radius: every caller, importer, implementor, entrypoint,
/// affected test, and owned unit downstream of `target` (node ID, file path, or symbol query).
pub fn blast_radius(tree: &Path, target: &str, depth: usize, limit: usize) -> anyhow::Result<(ImpactResult, String)> {
    let db = FlowDb::open_or_rebuild(tree)?;
    let all_nodes = db.all_nodes()?;
    let all_edges = db.all_edges()?;
    blast_radius_with_graph(&all_nodes, &all_edges, target, depth, limit)
}

/// Execute `blast_radius` directly against preloaded in-memory nodes and edges.
pub fn blast_radius_with_graph(
    all_nodes: &[Node],
    all_edges: &[Edge],
    target: &str,
    depth: usize,
    limit: usize,
) -> anyhow::Result<(ImpactResult, String)> {
    let hops = depth.clamp(1, 4);
    let cap = limit.clamp(1, 80);
    let trimmed = target.trim();

    let mut roots: Vec<Node> = Vec::new();
    let mut root_ids: BTreeSet<String> = BTreeSet::new();
    if let Some(exact) = all_nodes.iter().find(|n| n.id == trimmed) {
        root_ids.insert(exact.id.clone());
        roots.push(exact.clone());
    } else {
        let by_path: Vec<&Node> = all_nodes.iter().filter(|n| n.path == trimmed).collect();
        if !by_path.is_empty() {
            for n in &by_path {
                if n.kind != NodeKind::File && root_ids.insert(n.id.clone()) {
                    roots.push((*n).clone());
                }
            }
            if roots.is_empty()
                && let Some(file_n) = by_path.first()
            {
                root_ids.insert(file_n.id.clone());
                roots.push((*file_n).clone());
            }
        } else {
            let hits = hybrid_search(all_nodes, all_edges, trimmed, 3, true);
            if let Some(top) = hits.hits.into_iter().next() {
                root_ids.insert(top.node.id.clone());
                roots.push(top.node);
            }
        }
    }

    let node_by_id: HashMap<&str, &Node> = all_nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut incoming: HashMap<&str, Vec<&Edge>> = HashMap::new();
    for e in all_edges {
        incoming.entry(e.to.as_str()).or_default().push(e);
    }

    let mut visited: BTreeSet<String> = root_ids.clone();
    let mut queue: VecDeque<(String, usize)> = root_ids.iter().map(|id| (id.clone(), 0)).collect();
    let mut impacted: Vec<ImpactedNode> = Vec::new();
    let mut tests: BTreeMap<String, Node> = BTreeMap::new();
    let mut entrypoints: BTreeMap<String, Node> = BTreeMap::new();
    let mut units: BTreeSet<String> = BTreeSet::new();
    let mut files: BTreeSet<String> = BTreeSet::new();
    let mut truncated = false;

    for r in &roots {
        if let Some(owner) = &r.owner {
            units.insert(owner.clone());
        }
        if !r.path.is_empty() {
            files.insert(r.path.clone());
        }
    }

    while let Some((cur, d)) = queue.pop_front() {
        if d >= hops {
            continue;
        }
        let Some(edges) = incoming.get(cur.as_str()) else { continue };
        for e in edges {
            let Some(&src) = node_by_id.get(e.from.as_str()) else { continue };
            if src.kind == NodeKind::Unit {
                continue;
            }
            if !visited.insert(src.id.clone()) {
                continue;
            }
            if e.kind == EdgeKind::Tests || tm_core::is_test_path(&src.path) {
                tests.insert(src.id.clone(), src.clone());
            } else {
                if impacted.len() >= cap {
                    truncated = true;
                } else {
                    impacted.push(ImpactedNode {
                        depth: d + 1,
                        via: e.kind,
                        node: src.clone(),
                    });
                }
                if src.exported && src.kind != NodeKind::File {
                    entrypoints.insert(src.id.clone(), src.clone());
                }
                if let Some(owner) = &src.owner {
                    units.insert(owner.clone());
                }
                if !src.path.is_empty() {
                    files.insert(src.path.clone());
                }
                queue.push_back((src.id.clone(), d + 1));
            }
        }
    }

    let risk = match (impacted.len(), entrypoints.len()) {
        (0..=3, 0..=1) => "low",
        (0..=10, 0..=4) => "medium",
        (0..=24, _) => "high",
        _ => "critical",
    }
    .to_string();

    let result = ImpactResult {
        target: trimmed.to_string(),
        roots: roots.clone(),
        depth: hops,
        risk: risk.clone(),
        impacted: impacted.clone(),
        entrypoints: entrypoints.into_values().collect(),
        affected_tests: tests.into_values().collect(),
        impacted_units: units.into_iter().collect(),
        impacted_files: files.into_iter().collect(),
        truncated,
    };

    let mut text = format!(
        "impact `{trimmed}` (risk: {risk}, {} root(s), {} impacted symbol(s), {} file(s), {} test(s))\n",
        result.roots.len(),
        result.impacted.len(),
        result.impacted_files.len(),
        result.affected_tests.len()
    );
    if !result.impacted_units.is_empty() {
        let _ = writeln!(text, "units: {}", result.impacted_units.join(", "));
    }
    for item in result.impacted.iter().take(25) {
        let _ = writeln!(
            text,
            "- [hop {}|{}] {} ({}:{})",
            item.depth,
            item.via.as_str(),
            item.node.id,
            item.node.path,
            item.node.span[0]
        );
    }
    if !result.affected_tests.is_empty() {
        text.push_str("affected tests:\n");
        for t in &result.affected_tests {
            let _ = writeln!(text, "  * {} ({}:{})", t.id, t.path, t.span[0]);
        }
    }
    Ok((result, text))
}

/// Static source-to-sink taint risk trace across function call chains.
pub fn trace_taint(tree: &Path, target: Option<&str>, max_depth: usize) -> anyhow::Result<(TaintResult, String)> {
    let db = FlowDb::open_or_rebuild(tree)?;
    let all_nodes = db.all_nodes()?;
    let all_edges = db.all_edges()?;
    trace_taint_with_graph(tree, &all_nodes, &all_edges, target, max_depth)
}

/// Execute `trace_taint` directly against preloaded in-memory nodes and edges.
pub fn trace_taint_with_graph(
    tree: &Path,
    all_nodes: &[Node],
    all_edges: &[Edge],
    target: Option<&str>,
    max_depth: usize,
) -> anyhow::Result<(TaintResult, String)> {
    let hops = max_depth.clamp(1, 5);

    let scoped_ids: Option<BTreeSet<String>> = target.map(|t| {
        let hits = hybrid_search(all_nodes, all_edges, t, 5, false);
        hits.hits.into_iter().map(|h| h.node.id).collect()
    });

    let node_by_id: HashMap<&str, &Node> = all_nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut call_out: HashMap<&str, Vec<&Node>> = HashMap::new();
    for e in all_edges {
        if matches!(e.kind, EdgeKind::Calls | EdgeKind::CallsEndpoint)
            && let (Some(&src), Some(&dst)) = (node_by_id.get(e.from.as_str()), node_by_id.get(e.to.as_str()))
        {
            call_out.entry(src.id.as_str()).or_default().push(dst);
        }
    }

    let mut source_nodes: Vec<(&Node, String)> = Vec::new();
    let mut sink_map: HashMap<&str, (String, String)> = HashMap::new();
    let mut sanitized_nodes: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut scanned = 0usize;

    for n in all_nodes {
        if matches!(n.kind, NodeKind::File | NodeKind::Unit) || tm_core::is_test_path(&n.path) {
            continue;
        }
        let Ok(slice) = read_node_source_slice(tree, n) else { continue };
        scanned += 1;
        let lower = slice.code.to_ascii_lowercase();
        if SANITIZERS.iter().any(|s| lower.contains(&s.to_ascii_lowercase())) {
            sanitized_nodes.insert(n.id.as_str());
        }

        if let Some(src_pat) = TAINT_SOURCES.iter().find(|pat| lower.contains(&pat.to_ascii_lowercase()))
            && scoped_ids.as_ref().is_none_or(|s| s.contains(&n.id))
        {
            source_nodes.push((n, (*src_pat).to_string()));
        }
        if let Some((kind, sink_pat)) = TAINT_SINKS.iter().find(|(_, pat)| lower.contains(&pat.to_ascii_lowercase())) {
            sink_map.insert(n.id.as_str(), ((*kind).to_string(), (*sink_pat).to_string()));
        }
    }

    let mut findings: Vec<TaintFinding> = Vec::new();
    let mut seen_pairs: BTreeSet<(String, String)> = BTreeSet::new();

    for (src, src_hint) in source_nodes {
        // BFS call chain from source node to any sink node up to `hops`.
        let mut queue: VecDeque<Vec<&Node>> = VecDeque::new();
        let mut visited: BTreeSet<&str> = BTreeSet::new();
        visited.insert(src.id.as_str());
        queue.push_back(vec![src]);

        while let Some(chain) = queue.pop_front() {
            let tail = *chain.last().unwrap();
            if let Some((sink_kind, sink_hint)) = sink_map.get(tail.id.as_str())
                && seen_pairs.insert((src.id.clone(), tail.id.clone()))
            {
                let path_str = chain.iter().map(|n| n.name.as_str()).collect::<Vec<_>>().join(" -> ");
                let is_sanitized = chain.iter().any(|n| sanitized_nodes.contains(n.id.as_str()));
                findings.push(TaintFinding {
                    sink_kind: sink_kind.clone(),
                    source_hint: src_hint.clone(),
                    sink_hint: sink_hint.clone(),
                    sanitized: is_sanitized,
                    path: chain.iter().map(|&n| n.clone()).collect(),
                    evidence: format!("{path_str} (`{src_hint}` -> `{sink_hint}`)"),
                });
                if findings.len() >= 25 {
                    break;
                }
            }
            if chain.len() > hops {
                continue;
            }
            if let Some(callees) = call_out.get(tail.id.as_str()) {
                for &callee in callees {
                    if visited.insert(callee.id.as_str()) {
                        let mut next = chain.clone();
                        next.push(callee);
                        queue.push_back(next);
                    }
                }
            }
        }
        if findings.len() >= 25 {
            break;
        }
    }

    // Prioritize unsanitized findings first.
    findings.sort_by_key(|f| (f.sanitized, f.path.len()));

    let mut text = if findings.is_empty() {
        format!("No source-to-sink taint paths detected across {scanned} scanned symbol(s).")
    } else {
        format!(
            "taint scan ({} path(s) across {scanned} symbol(s)):\n",
            findings.len()
        )
    };
    for f in &findings {
        let tag = if f.sanitized { "guarded" } else { "UNSANITIZED" };
        let _ = writeln!(text, "- [{tag}|{}] {}", f.sink_kind, f.evidence);
    }
    Ok((
        TaintResult {
            target: target.map(str::to_string),
            findings,
            scanned_nodes: scanned,
        },
        text,
    ))
}

fn outgoing_label(kind: EdgeKind) -> &'static str {
    match kind {
        EdgeKind::Calls => "callee",
        EdgeKind::Imports => "imports",
        EdgeKind::Inherits => "inherits",
        EdgeKind::Implements => "implements",
        EdgeKind::ContractOf => "contract",
        EdgeKind::Tests => "tests",
        EdgeKind::CallsEndpoint => "calls_endpoint",
        EdgeKind::Owns => "owns",
    }
}

fn incoming_label(kind: EdgeKind) -> &'static str {
    match kind {
        EdgeKind::Calls => "caller",
        EdgeKind::Imports => "imported_by",
        EdgeKind::Inherits => "subclass",
        EdgeKind::Implements => "implementor",
        EdgeKind::ContractOf => "used_by",
        EdgeKind::Tests => "tested_by",
        EdgeKind::CallsEndpoint => "endpoint_caller",
        EdgeKind::Owns => "owned_by",
    }
}

/// Shortest call/import/endpoint path between two symbols or files in `.flow`.
pub fn trace_path_with_graph(
    all_nodes: &[Node],
    all_edges: &[Edge],
    from_query: &str,
    to_query: &str,
    depth: usize,
) -> anyhow::Result<(Vec<Node>, String)> {
    let max_hops = depth.clamp(1, 8);
    let resolve_ids = |q: &str| -> BTreeSet<String> {
        let trimmed = q.trim();
        let exact_matches: BTreeSet<String> = all_nodes
            .iter()
            .filter(|n| n.id == trimmed || n.name == trimmed)
            .map(|n| n.id.clone())
            .collect();
        if !exact_matches.is_empty() {
            return exact_matches;
        }
        hybrid_search(all_nodes, all_edges, trimmed, 1, true)
            .hits
            .into_iter()
            .map(|h| h.node.id)
            .collect()
    };
    let start_ids = resolve_ids(from_query);
    let goal_ids = resolve_ids(to_query);
    if start_ids.is_empty() || goal_ids.is_empty() {
        return Ok((
            Vec::new(),
            format!("No matching nodes found for `{from_query}` -> `{to_query}`."),
        ));
    }

    let node_by_id: HashMap<&str, &Node> = all_nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut adj: HashMap<&str, Vec<(&Node, &'static str)>> = HashMap::new();
    for e in all_edges {
        if e.kind == EdgeKind::Owns {
            continue;
        }
        if let (Some(&src), Some(&dst)) = (node_by_id.get(e.from.as_str()), node_by_id.get(e.to.as_str())) {
            adj.entry(src.id.as_str())
                .or_default()
                .push((dst, outgoing_label(e.kind)));
        }
    }

    let mut queue: VecDeque<Vec<(&Node, Option<&'static str>)>> = VecDeque::new();
    let mut visited: BTreeSet<&str> = BTreeSet::new();
    for sid in &start_ids {
        if let Some(&n) = node_by_id.get(sid.as_str()) {
            visited.insert(n.id.as_str());
            queue.push_back(vec![(n, None)]);
        }
    }

    while let Some(chain) = queue.pop_front() {
        let (tail, _) = *chain.last().unwrap();
        if goal_ids.contains(&tail.id) && chain.len() > 1 {
            let mut text = format!(
                "path `{from_query}` -> `{to_query}` ({} hop(s)):\n",
                chain.len() - 1
            );
            for (idx, (n, edge_lbl)) in chain.iter().enumerate() {
                let prefix = match edge_lbl {
                    Some(lbl) => format!("  {idx}. [{lbl}] "),
                    None => "  start: ".into(),
                };
                let _ = writeln!(text, "{prefix}{} ({}:{})", n.id, n.path, n.span[0]);
            }
            let nodes_out = chain.into_iter().map(|(n, _)| n.clone()).collect();
            return Ok((nodes_out, text));
        }
        if chain.len() > max_hops {
            continue;
        }
        if let Some(neighbors) = adj.get(tail.id.as_str()) {
            for &(next, lbl) in neighbors {
                if visited.insert(next.id.as_str()) {
                    let mut next_chain = chain.clone();
                    next_chain.push((next, Some(lbl)));
                    queue.push_back(next_chain);
                }
            }
        }
    }

    Ok((
        Vec::new(),
        format!("No directed path within {max_hops} hops from `{from_query}` to `{to_query}`."),
    ))
}

fn rel_priority(rel: &ContextRelation) -> (u8, u8) {
    let conf = match rel.conf {
        Confidence::Exact => 3,
        Confidence::Import => 2,
        Confidence::Name => 1,
    };
    let kind = match rel.edge_kind {
        EdgeKind::ContractOf => 6,
        EdgeKind::Implements | EdgeKind::Inherits => 5,
        EdgeKind::Calls | EdgeKind::CallsEndpoint => 4,
        EdgeKind::Imports => 3,
        EdgeKind::Tests => 2,
        EdgeKind::Owns => 1,
    };
    (conf, kind)
}

fn clip_with_ellipses(text: &str, max_bytes: usize) -> (String, bool) {
    if text.len() <= max_bytes {
        return (text.to_string(), false);
    }
    let mut end = max_bytes.saturating_sub(20);
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (format!("{}\n... (truncated)", &text[..end]), true)
}

pub fn format_smart_context_json(res: &SmartContextResult) -> Value {
    json!({
        "query": res.query,
        "budget_chars": res.budget_chars,
        "focus": res.focus,
        "relations": res.relations,
        "affected_tests": res.affected_tests,
        "federated_matches": res.federated_matches,
        "omitted": res.omitted,
        "stats": res.stats,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    fn temp_repo(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tm-flow-ret-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("tests")).unwrap();
        dir
    }

    #[test]
    fn smart_context_impact_taint_and_federation_work_end_to_end() {
        let dir = temp_repo("full");
        let pad: String = (0..120).map(|i| format!("def filler_{i}():\n    return {i}\n\n")).collect();
        std::fs::write(
            dir.join("src/db.py"),
            format!("{pad}class Repo:\n    def query(self, sql: str) -> list:\n        return execute(sql)\n"),
        )
        .unwrap();
        std::fs::write(
            dir.join("src/handler.py"),
            "from src.db import Repo\n\ndef handle_user(request, repo: Repo) -> list:\n    q = request.query\n    return repo.query(q)\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("tests/test_handler.py"),
            "from src.handler import handle_user\n\ndef test_handle():\n    assert handle_user is not None\n",
        )
        .unwrap();
        build(&dir).unwrap();

        let (smart, text) = smart_context(&dir, "handle_user", 4000, 2, true, &[]).unwrap();
        assert!(!smart.focus.is_empty());
        assert!(text.contains("def handle_user"), "{text}");
        assert!(smart.stats.saved_pct > 50.0, "expected large token savings: {:?}", smart.stats);
        assert!(smart.affected_tests.iter().any(|t| t.path.contains("test_handler.py")));

        let (imp, itext) = blast_radius(&dir, "py:src/db.py#Repo.query", 3, 20).unwrap();
        assert!(imp.impacted.iter().any(|n| n.node.name == "handle_user"), "{itext}");
        assert!(!imp.affected_tests.is_empty(), "{itext}");

        let ws2 = temp_repo("ws2");
        std::fs::write(
            ws2.join("src/client.ts"),
            "export function fetchHandleUser(id: string) { return id; }\n",
        )
        .unwrap();
        build(&ws2).unwrap();
        let (fed, ftext) = federated_search(&[dir.clone(), ws2.clone()], "handle user", 10).unwrap();
        assert!(fed.len() >= 2, "{ftext}");

        let (taint, ttext) = trace_taint(&dir, None, 4).unwrap();
        assert!(taint.scanned_nodes >= 2, "{ttext}");

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&ws2);
    }
}
