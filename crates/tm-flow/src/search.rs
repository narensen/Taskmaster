//! Hybrid retrieval engine: identifier-aware BM25 + hashed character-trigram
//! semantic vectors + structural graph centrality.
//!
//! Designed to run 100% locally with zero external embedding APIs or network calls.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::model::{Edge, EdgeKind, Node, NodeKind};

const VECTOR_DIMS: usize = 256;
const STOP_WORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "do", "for", "from", "has", "have", "in",
    "into", "is", "it", "its", "of", "on", "or", "that", "the", "this", "to", "use", "with",
];

/// Detailed breakdown for a single ranked retrieval hit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub node: Node,
    pub score: f64,
    pub bm25: f64,
    pub vector: f64,
    pub centrality: f64,
    pub exact_bonus: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matched_terms: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SearchResult {
    pub query: String,
    pub hits: Vec<SearchHit>,
    pub truncated: bool,
}

/// Feature toggles and fusion weights for ablation/sensitivity evaluation of localization.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SearchConfig {
    pub use_ast: bool,
    pub use_anchors: bool,
    pub use_trigram: bool,
    pub use_graph: bool,
    pub use_file_bm25: bool,
    pub w_bm25: f64,
    pub w_ast: f64,
    pub w_rrf: f64,
    pub rrf_k: f64,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            use_ast: true,
            use_anchors: true,
            use_trigram: true,
            use_graph: true,
            use_file_bm25: true,
            w_bm25: 0.58,
            w_ast: 0.42,
            w_rrf: 3.5,
            rrf_k: 25.0,
        }
    }
}

impl SearchConfig {
    /// Parse an ablation profile name (`all`, `bm25_only`, `bm25_ast`, `no_anchors`, `no_trigram`, `no_graph`, `no_ast`, `no_file_bm25`).
    pub fn from_ablation(mode: &str) -> Self {
        match mode.trim().to_ascii_lowercase().as_str() {
            "bm25" | "bm25_only" | "file_bm25" => Self {
                use_ast: false,
                use_anchors: false,
                use_trigram: false,
                use_graph: false,
                use_file_bm25: true,
                ..Self::default()
            },
            "bm25_ast" | "ast_bm25" => Self {
                use_ast: true,
                use_anchors: false,
                use_trigram: false,
                use_graph: false,
                use_file_bm25: true,
                ..Self::default()
            },
            "bm25_ast_anchors" | "no_trigram_graph" => Self {
                use_ast: true,
                use_anchors: true,
                use_trigram: false,
                use_graph: false,
                use_file_bm25: true,
                ..Self::default()
            },
            "no_anchors" => Self {
                use_anchors: false,
                ..Self::default()
            },
            "no_trigram" => Self {
                use_trigram: false,
                ..Self::default()
            },
            "no_graph" => Self {
                use_graph: false,
                ..Self::default()
            },
            "no_ast" => Self {
                use_ast: false,
                ..Self::default()
            },
            "no_file_bm25" | "ast_graph_only" => Self {
                use_file_bm25: false,
                ..Self::default()
            },
            _ => Self::default(),
        }
    }

    /// Language-aware default policy: `Full \ 3-gram` on Python repos and `bm25_ast` on polyglot repos.
    pub fn for_auto_language(nodes: &[Node]) -> Self {
        match detect_dominant_language(nodes) {
            "python" => Self::from_ablation("no_trigram"),
            _ => Self::from_ablation("bm25_ast"),
        }
    }

    /// Override fusion weights from `"w_bm25,w_ast,w_rrf[,rrf_k]"`.
    pub fn with_weights(mut self, spec: &str) -> Self {
        let parts: Vec<f64> = spec
            .split(',')
            .filter_map(|s| s.trim().parse::<f64>().ok())
            .collect();
        if let Some(&v) = parts.first() {
            self.w_bm25 = v;
        }
        if let Some(&v) = parts.get(1) {
            self.w_ast = v;
        }
        if let Some(&v) = parts.get(2) {
            self.w_rrf = v;
        }
        if let Some(&v) = parts.get(3)
            && v > 0.0
        {
            self.rrf_k = v;
        }
        self
    }
}

/// Detect the dominant source language among indexed `File` nodes.
pub fn detect_dominant_language(nodes: &[Node]) -> &'static str {
    let mut py = 0usize;
    let mut rs = 0usize;
    let mut go = 0usize;
    let mut ts = 0usize;
    for n in nodes {
        if n.kind != NodeKind::File {
            continue;
        }
        let low = n.path.to_ascii_lowercase();
        if low.ends_with(".py") {
            py += 1;
        } else if low.ends_with(".rs") {
            rs += 1;
        } else if low.ends_with(".go") {
            go += 1;
        } else if low.ends_with(".ts")
            || low.ends_with(".tsx")
            || low.ends_with(".js")
            || low.ends_with(".jsx")
            || low.ends_with(".mts")
            || low.ends_with(".cts")
        {
            ts += 1;
        }
    }
    let best = [("python", py), ("rust", rs), ("go", go), ("typescript", ts)]
        .into_iter()
        .max_by_key(|(_, c)| *c);
    match best {
        Some((lang, count)) if count > 0 => lang,
        _ => "other",
    }
}

/// File-level localization hit aggregated from symbol-level evidence + path matches.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileHit {
    pub path: String,
    pub score: f64,
    pub top_symbols: Vec<String>,
    pub hit_count: usize,
}

fn query_explicitly_targets_tests(query: &str) -> bool {
    query.split_whitespace().any(|raw| {
        let low = raw
            .trim_matches(|c: char| {
                !c.is_ascii_alphanumeric() && c != '/' && c != '_' && c != '.' && c != '-'
            })
            .to_ascii_lowercase();
        low.contains("tests/")
            || low.contains("testing/")
            || low.contains("/test/")
            || low.ends_with(".spec.ts")
            || low.ends_with(".spec.js")
            || low.ends_with("_test.rs")
            || low.ends_with("_test.go")
            || (low.starts_with("test_")
                && (low.ends_with(".py") || low.ends_with(".ts") || low.ends_with(".rs")))
    })
}

/// Tokenize code identifiers, signatures, paths, and natural-language phrases into
/// lowercased sub-terms (handling `camelCase`, `PascalCase`, `snake_case`, `::`, `/`, `.`).
pub fn tokenize_terms(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen_run = String::new();

    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            seen_run.push(ch);
        } else if !seen_run.is_empty() {
            push_split_ident(&seen_run, &mut out);
            seen_run.clear();
        }
    }
    if !seen_run.is_empty() {
        push_split_ident(&seen_run, &mut out);
    }
    out
}

fn push_split_ident(raw: &str, out: &mut Vec<String>) {
    let whole_lower: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if whole_lower.len() >= 2 && !is_stop_word(&whole_lower) {
        out.push(whole_lower.clone());
    }

    let mut cur = String::new();
    let chars: Vec<char> = raw.chars().collect();
    for (idx, &ch) in chars.iter().enumerate() {
        if ch == '_' {
            push_piece(&cur, out);
            cur.clear();
            continue;
        }
        let is_boundary = if cur.is_empty() {
            false
        } else {
            let prev = chars[idx - 1];
            let next_is_lower = chars.get(idx + 1).is_some_and(|n| n.is_ascii_lowercase());
            (ch.is_ascii_uppercase() && (prev.is_ascii_lowercase() || (prev.is_ascii_uppercase() && next_is_lower)))
                || (ch.is_ascii_digit() && !prev.is_ascii_digit())
                || (!ch.is_ascii_digit() && prev.is_ascii_digit())
        };
        if is_boundary {
            push_piece(&cur, out);
            cur.clear();
        }
        cur.push(ch.to_ascii_lowercase());
    }
    push_piece(&cur, out);
}

fn push_piece(piece: &str, out: &mut Vec<String>) {
    if piece.len() >= 2 && !is_stop_word(piece) {
        if out.last().is_some_and(|last| last == piece) {
            return;
        }
        out.push(piece.to_string());
    }
}

fn is_stop_word(term: &str) -> bool {
    STOP_WORDS.contains(&term)
}

/// Build an L2-normalized signed feature-hashed vector (`VECTOR_DIMS` buckets) over
/// identifier subtokens and character trigrams (works well for fuzzy & conceptual queries).
pub fn embed_text(text: &str) -> [f32; VECTOR_DIMS] {
    let mut vec = [0.0_f32; VECTOR_DIMS];
    let terms = tokenize_terms(text);
    for term in &terms {
        add_feature(&mut vec, term.as_bytes(), 2.0);
        let bytes = term.as_bytes();
        if bytes.len() >= 3 {
            for win in bytes.windows(3) {
                add_feature(&mut vec, win, 1.0);
            }
        }
    }
    let norm: f32 = vec.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm > 1e-6 {
        for v in &mut vec {
            *v /= norm;
        }
    }
    vec
}

fn add_feature(vec: &mut [f32; VECTOR_DIMS], feature: &[u8], weight: f32) {
    let h = fnv1a_64(feature);
    let idx = (h as usize) & (VECTOR_DIMS - 1);
    let sign = if (h >> 63) == 0 { 1.0_f32 } else { -1.0_f32 };
    vec[idx] += sign * weight;
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn cosine(a: &[f32; VECTOR_DIMS], b: &[f32; VECTOR_DIMS]) -> f64 {
    let mut dot = 0.0_f64;
    for i in 0..VECTOR_DIMS {
        dot += (a[i] as f64) * (b[i] as f64);
    }
    dot.max(0.0)
}

struct DocEntry<'a> {
    node: &'a Node,
    exact_tf: Vec<f64>,
    soft_tf: Vec<f64>,
    len: f64,
    vec: [f32; VECTOR_DIMS],
    in_degree: usize,
    out_degree: usize,
}

/// Rank all indexed nodes against `query` using BM25 + semantic trigram vectors + graph centrality.
pub fn hybrid_search(
    nodes: &[Node],
    edges: &[Edge],
    query: &str,
    limit: usize,
    include_files: bool,
) -> SearchResult {
    hybrid_search_with_config(nodes, edges, query, limit, include_files, SearchConfig::default())
}

/// Rank all indexed nodes against `query` with explicit ablation configuration.
pub fn hybrid_search_with_config(
    nodes: &[Node],
    edges: &[Edge],
    query: &str,
    limit: usize,
    include_files: bool,
    cfg: SearchConfig,
) -> SearchResult {
    let trimmed = query.trim();
    let cap = limit.max(1);
    if nodes.is_empty() {
        return SearchResult {
            query: trimmed.to_string(),
            hits: Vec::new(),
            truncated: false,
        };
    }

    let mut in_deg: HashMap<&str, usize> = HashMap::new();
    let mut out_deg: HashMap<&str, usize> = HashMap::new();
    for e in edges {
        *out_deg.entry(e.from.as_str()).or_insert(0) += 1;
        *in_deg.entry(e.to.as_str()).or_insert(0) += 1;
    }

    if trimmed.is_empty() {
        let mut ranked: Vec<SearchHit> = nodes
            .iter()
            .filter(|n| include_files || n.kind != NodeKind::File)
            .map(|n| {
                let ind = *in_deg.get(n.id.as_str()).unwrap_or(&0);
                let outd = *out_deg.get(n.id.as_str()).unwrap_or(&0);
                let cent = centrality_score(n, ind, outd);
                SearchHit {
                    node: n.clone(),
                    score: cent,
                    bm25: 0.0,
                    vector: 0.0,
                    centrality: cent,
                    exact_bonus: 0.0,
                    matched_terms: Vec::new(),
                }
            })
            .collect();
        ranked.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.node.path.cmp(&b.node.path))
                .then_with(|| a.node.id.cmp(&b.node.id))
        });
        let truncated = ranked.len() > cap;
        ranked.truncate(cap);
        return SearchResult {
            query: String::new(),
            hits: ranked,
            truncated,
        };
    }

    let query_terms = tokenize_terms(trimmed);
    let unique_q: Vec<String> = {
        let mut set = HashSet::new();
        let mut v = Vec::new();
        for t in &query_terms {
            if set.insert(t.clone()) {
                v.push(t.clone());
            }
        }
        v
    };
    let query_vec = if cfg.use_trigram {
        embed_text(trimmed)
    } else {
        [0.0_f32; VECTOR_DIMS]
    };
    let lower_q = trimmed.to_ascii_lowercase();
    let wants_tests = query_explicitly_targets_tests(trimmed);

    // Map node id -> doc for Class/Type/Contract nodes so child Methods inherit
    // their container's docstring when ranking conceptual queries.
    let mut container_docs: HashMap<&str, &str> = HashMap::new();
    for n in nodes {
        if matches!(n.kind, NodeKind::Class | NodeKind::Type | NodeKind::Contract)
            && let Some(doc) = n.doc.as_deref()
        {
            container_docs.insert(n.id.as_str(), doc);
        }
    }

    let qlen = unique_q.len();
    let mut docs: Vec<DocEntry<'_>> = Vec::with_capacity(nodes.len().min(512));
    let mut df: Vec<usize> = vec![0; qlen];
    let mut total_len = 0.0_f64;
    let mut doc_count = 0usize;

    for n in nodes {
        if !include_files && n.kind == NodeKind::File {
            continue;
        }
        doc_count += 1;
        let parent_doc = n
            .parent
            .as_deref()
            .and_then(|p| container_docs.get(p).copied());
        let mut exact_tf = vec![0.0_f64; qlen];
        let mut soft_tf = vec![0.0_f64; qlen];
        let mut seen_exact = vec![false; qlen];
        let mut len = 0.0_f64;

        len += accumulate_field_terms(&n.name, 5.5, &unique_q, &mut exact_tf, &mut soft_tf, &mut seen_exact);
        len += accumulate_field_terms(&n.sig, 2.2, &unique_q, &mut exact_tf, &mut soft_tf, &mut seen_exact);
        if let Some(doc) = &n.doc {
            len += accumulate_field_terms(doc, 2.0, &unique_q, &mut exact_tf, &mut soft_tf, &mut seen_exact);
        }
        if let Some(pdoc) = parent_doc {
            len += accumulate_field_terms(pdoc, 1.5, &unique_q, &mut exact_tf, &mut soft_tf, &mut seen_exact);
        }
        if cfg.use_anchors
            && let Some(anchors) = &n.anchors
        {
            len += accumulate_field_terms(anchors, 1.35, &unique_q, &mut exact_tf, &mut soft_tf, &mut seen_exact);
        }
        len += accumulate_field_terms(&n.path, 1.4, &unique_q, &mut exact_tf, &mut soft_tf, &mut seen_exact);
        if let Some(parent) = &n.parent {
            len += accumulate_field_terms(parent, 0.5, &unique_q, &mut exact_tf, &mut soft_tf, &mut seen_exact);
        }
        let len = len.max(1.0);
        total_len += len;

        let mut any_match = false;
        for qi in 0..qlen {
            if seen_exact[qi] {
                df[qi] += 1;
                any_match = true;
            } else if soft_tf[qi] > 0.0 {
                any_match = true;
            }
        }
        let exact_bonus = exact_match_bonus(n, &lower_q);
        // On large graphs (>400 nodes), skip storing or embedding non-matching zero-vector noise nodes.
        if !any_match && exact_bonus == 0.0 && doc_count > 400 {
            continue;
        }

        let vec = if cfg.use_trigram && (any_match || doc_count <= 400) {
            let mut semantic_text = format!("{} {} {}", n.name, n.sig, n.path);
            if let Some(doc) = &n.doc {
                semantic_text.push(' ');
                semantic_text.push_str(doc);
            }
            if let Some(pdoc) = parent_doc {
                semantic_text.push(' ');
                semantic_text.push_str(pdoc);
            }
            if cfg.use_anchors
                && let Some(anchors) = &n.anchors
            {
                semantic_text.push(' ');
                semantic_text.push_str(anchors);
            }
            embed_text(&semantic_text)
        } else {
            [0.0_f32; VECTOR_DIMS]
        };
        docs.push(DocEntry {
            node: n,
            exact_tf,
            soft_tf,
            len,
            vec,
            in_degree: *in_deg.get(n.id.as_str()).unwrap_or(&0),
            out_degree: *out_deg.get(n.id.as_str()).unwrap_or(&0),
        });
    }

    if docs.is_empty() || doc_count == 0 {
        return SearchResult {
            query: trimmed.to_string(),
            hits: Vec::new(),
            truncated: false,
        };
    }

    let n_docs = doc_count as f64;
    let avg_dl = (total_len / n_docs).max(1.0);
    let k1 = 1.2_f64;
    let b = 0.75_f64;

    let mut hits: Vec<SearchHit> = Vec::new();
    for doc in &docs {
        let mut bm25 = 0.0_f64;
        let mut matched_terms = Vec::new();

        for (qi, qterm) in unique_q.iter().enumerate() {
            let doc_freq = df[qi] as f64;
            let idf = ((n_docs - doc_freq + 0.5) / (doc_freq + 0.5) + 1.0).ln().max(0.1);

            let raw_tf = if doc.exact_tf[qi] > 0.0 {
                doc.exact_tf[qi]
            } else {
                doc.soft_tf[qi]
            };

            if raw_tf > 0.0 {
                matched_terms.push(qterm.clone());
                let denom = raw_tf + k1 * (1.0 - b + b * (doc.len / avg_dl));
                bm25 += idf * ((raw_tf * (k1 + 1.0)) / denom);
            }
        }

        let vector = if cfg.use_trigram {
            cosine(&query_vec, &doc.vec)
        } else {
            0.0
        };
        let centrality = if cfg.use_graph {
            centrality_score(doc.node, doc.in_degree, doc.out_degree)
        } else {
            0.0
        };
        let exact_bonus = exact_match_bonus(doc.node, &lower_q);

        // Filter out pure noise when query is non-empty.
        if matched_terms.is_empty() && exact_bonus == 0.0 && vector < 0.22 {
            continue;
        }

        // Coverage multiplier rewards hitting multiple distinct concepts in a multi-word query.
        let coverage = if unique_q.is_empty() {
            1.0
        } else {
            1.0 + 0.4 * (matched_terms.len() as f64 / unique_q.len() as f64)
        };
        let path_low = doc.node.path.to_ascii_lowercase();
        let path_terms: HashSet<String> = tokenize_terms(&path_low).into_iter().collect();
        let path_hits = unique_q
            .iter()
            .filter(|t| t.len() >= 3 && path_terms.contains(t.as_str()))
            .count() as f64;
        let path_boost = path_hits * 1.8;

        let is_test = tm_core::is_test_path(&doc.node.path)
            || path_low.starts_with("testing/")
            || path_low.contains("/testing/");
        let is_non_prod = !is_test && is_test_or_non_prod_path(&doc.node.path);
        let test_penalty = if !wants_tests && is_test {
            0.32
        } else if !wants_tests && is_non_prod {
            0.38
        } else {
            1.0
        };

        let combined = ((bm25 * coverage) + (vector * 4.5) + centrality + exact_bonus + path_boost) * test_penalty;
        hits.push(SearchHit {
            node: doc.node.clone(),
            score: combined,
            bm25,
            vector,
            centrality,
            exact_bonus,
            matched_terms,
        });
    }

    // 1-hop spreading activation across structural edges (test -> tested target, callee -> caller).
    if cfg.use_graph {
        let node_by_id: HashMap<&str, &Node> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
        let base_scores: HashMap<String, f64> = hits
            .iter()
            .map(|h| (h.node.id.clone(), h.score))
            .collect();
        let mut graph_boost: HashMap<&str, f64> = HashMap::new();
        for e in edges {
            let from_is_test = node_by_id
                .get(e.from.as_str())
                .is_some_and(|n| is_test_or_non_prod_path(&n.path));
            if let Some(&s_from) = base_scores.get(e.from.as_str())
                && s_from > 1.5
                && !node_by_id
                    .get(e.to.as_str())
                    .is_some_and(|n| is_test_or_non_prod_path(&n.path))
            {
                let w = if from_is_test || e.kind == EdgeKind::Tests {
                    0.42
                } else if matches!(e.kind, EdgeKind::Calls | EdgeKind::Inherits | EdgeKind::Implements) {
                    0.18
                } else {
                    0.0
                };
                if w > 0.0 {
                    let entry = graph_boost.entry(e.to.as_str()).or_insert(0.0);
                    *entry = (*entry + (s_from * w)).min(4.0);
                }
            }
            if let Some(&s_to) = base_scores.get(e.to.as_str())
                && s_to > 1.5
                && !from_is_test
                && matches!(e.kind, EdgeKind::Calls | EdgeKind::Imports)
            {
                let entry = graph_boost.entry(e.from.as_str()).or_insert(0.0);
                *entry = (*entry + (s_to * 0.22)).min(3.5);
            }
        }

        let mut hit_idx: HashMap<String, usize> = hits
            .iter()
            .enumerate()
            .map(|(i, h)| (h.node.id.clone(), i))
            .collect();
        for (nid, boost) in graph_boost {
            if let Some(&i) = hit_idx.get(nid) {
                hits[i].score += boost;
            } else if boost >= 1.8
                && let Some(&node) = node_by_id.get(nid)
                && (include_files || node.kind != NodeKind::File)
            {
                let idx = hits.len();
                hit_idx.insert(node.id.clone(), idx);
                hits.push(SearchHit {
                    node: node.clone(),
                    score: boost,
                    bm25: 0.0,
                    vector: 0.0,
                    centrality: centrality_score(
                        node,
                        *in_deg.get(node.id.as_str()).unwrap_or(&0),
                        *out_deg.get(node.id.as_str()).unwrap_or(&0),
                    ),
                    exact_bonus: 0.0,
                    matched_terms: Vec::new(),
                });
            }
        }
    }

    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.node.path.cmp(&b.node.path))
            .then_with(|| a.node.span.cmp(&b.node.span))
            .then_with(|| a.node.id.cmp(&b.node.id))
    });

    let truncated = hits.len() > cap;
    hits.truncate(cap);
    SearchResult {
        query: trimmed.to_string(),
        hits,
        truncated,
    }
}

fn is_test_or_non_prod_path(path: &str) -> bool {
    let low = path.to_ascii_lowercase();
    tm_core::is_test_path(path)
        || low.starts_with("testing/")
        || low.contains("/testing/")
        || low.starts_with("doc/")
        || low.starts_with("docs/")
        || low.contains("/doc/")
        || low.contains("/docs/")
        || low.contains("/example")
        || low.starts_with("examples/")
        || low.contains("/vendor/")
        || low.contains("/third_party/")
        || low.contains("/packages/")
}

/// Aggregate symbol-level hybrid search hits into ranked file-level localization targets.
pub fn hybrid_locate_files(
    nodes: &[Node],
    edges: &[Edge],
    query: &str,
    limit: usize,
) -> Vec<FileHit> {
    hybrid_locate_files_impl(None, nodes, edges, query, limit, SearchConfig::default())
}

/// Tree-aware file-level localization fusing AST/graph/anchor symbol scores with full-file BM25.
pub fn hybrid_locate_files_in_tree(
    tree: &std::path::Path,
    nodes: &[Node],
    edges: &[Edge],
    query: &str,
    limit: usize,
) -> Vec<FileHit> {
    hybrid_locate_files_impl(Some(tree), nodes, edges, query, limit, SearchConfig::default())
}

/// Tree-aware file-level localization with explicit ablation configuration.
pub fn hybrid_locate_files_in_tree_with_config(
    tree: &std::path::Path,
    nodes: &[Node],
    edges: &[Edge],
    query: &str,
    limit: usize,
    cfg: SearchConfig,
) -> Vec<FileHit> {
    hybrid_locate_files_impl(Some(tree), nodes, edges, query, limit, cfg)
}

fn hybrid_locate_files_impl(
    tree: Option<&std::path::Path>,
    nodes: &[Node],
    edges: &[Edge],
    query: &str,
    limit: usize,
    cfg: SearchConfig,
) -> Vec<FileHit> {
    let cap = limit.clamp(1, 50);
    let wants_tests = query_explicitly_targets_tests(query);
    let mut ast_scores: HashMap<String, (f64, Vec<String>, usize)> = HashMap::new();
    let mut max_ast = 0.0_f64;

    if cfg.use_ast {
        let search = hybrid_search_with_config(nodes, edges, query, 800, false, cfg);
        let mut by_file: HashMap<String, Vec<&SearchHit>> = HashMap::new();
        for hit in &search.hits {
            if hit.node.path.is_empty() {
                continue;
            }
            by_file.entry(hit.node.path.clone()).or_default().push(hit);
        }

        for (path, mut fhits) in by_file {
            fhits.sort_by(|a, b| b.score.total_cmp(&a.score));
            let top = fhits[0].score;
            let extra: f64 = fhits.iter().skip(1).take(3).map(|h| h.score * 0.35).sum();
            let top_symbols = fhits.iter().take(4).map(|h| h.node.id.clone()).collect();
            let penalty = if !wants_tests && is_test_or_non_prod_path(&path) {
                0.08
            } else {
                1.0
            };
            let s = (top + extra) * penalty;
            max_ast = max_ast.max(s);
            ast_scores.insert(path, (s, top_symbols, fhits.len()));
        }
    }

    let bm25_scores = if cfg.use_file_bm25 {
        tree.map(|root| fast_file_bm25(root, nodes, query, wants_tests))
            .unwrap_or_default()
    } else {
        HashMap::new()
    };

    let mut files: Vec<FileHit> = if bm25_scores.is_empty() {
        ast_scores
            .into_iter()
            .map(|(path, (score, top_symbols, hit_count))| FileHit {
                path,
                score,
                top_symbols,
                hit_count,
            })
            .collect()
    } else if ast_scores.is_empty() {
        bm25_scores
            .into_iter()
            .map(|(path, score)| FileHit {
                path,
                score,
                top_symbols: Vec::new(),
                hit_count: 0,
            })
            .collect()
    } else {
        let max_bm25 = bm25_scores.values().copied().fold(0.0_f64, f64::max).max(1e-6);
        let ast_denom = max_ast.max(1e-6);
        let mut ast_rank: HashMap<String, usize> = HashMap::new();
        {
            let mut ranked_ast: Vec<(&str, f64)> = ast_scores.iter().map(|(p, (s, _, _))| (p.as_str(), *s)).collect();
            ranked_ast.sort_by(|a, b| b.1.total_cmp(&a.1));
            for (idx, (p, _)) in ranked_ast.into_iter().enumerate() {
                ast_rank.insert(p.to_string(), idx + 1);
            }
        }
        let mut bm25_rank: HashMap<String, usize> = HashMap::new();
        {
            let mut ranked_b: Vec<(&str, f64)> = bm25_scores.iter().map(|(p, s)| (p.as_str(), *s)).collect();
            ranked_b.sort_by(|a, b| b.1.total_cmp(&a.1));
            for (idx, (p, _)) in ranked_b.into_iter().enumerate() {
                bm25_rank.insert(p.to_string(), idx + 1);
            }
        }

        let mut all_paths: HashSet<String> = ast_scores.keys().cloned().collect();
        all_paths.extend(bm25_scores.keys().cloned());

        all_paths
            .into_iter()
            .map(|path| {
                let (ast_s, top_symbols, hit_count) = ast_scores
                    .remove(&path)
                    .unwrap_or((0.0, Vec::new(), 0));
                let b_s = bm25_scores.get(&path).copied().unwrap_or(0.0);
                let mut rrf = 0.0_f64;
                if let Some(&r_a) = ast_rank.get(&path) {
                    rrf += 1.0 / (cfg.rrf_k + r_a as f64);
                }
                if let Some(&r_b) = bm25_rank.get(&path) {
                    rrf += 1.0 / (cfg.rrf_k + r_b as f64);
                }
                let fused = (cfg.w_bm25 * (b_s / max_bm25)) + (cfg.w_ast * (ast_s / ast_denom)) + (cfg.w_rrf * rrf);
                FileHit {
                    path,
                    score: fused,
                    top_symbols,
                    hit_count,
                }
            })
            .collect()
    };

    files.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.path.cmp(&b.path))
    });
    files.truncate(cap);
    files
}

fn accumulate_field_terms(
    text: &str,
    weight: f64,
    unique_q: &[String],
    exact: &mut [f64],
    soft: &mut [f64],
    seen_exact: &mut [bool],
) -> f64 {
    let terms = tokenize_terms(text);
    let len = terms.len() as f64 * weight;
    for tok in terms {
        for (qi, qt) in unique_q.iter().enumerate() {
            if tok == *qt {
                exact[qi] += weight;
                seen_exact[qi] = true;
            } else if tok.starts_with(qt.as_str()) || (qt.len() >= 4 && tok.contains(qt.as_str())) {
                soft[qi] += weight * 0.65;
            }
        }
    }
    len
}

fn fast_file_bm25(
    tree: &std::path::Path,
    nodes: &[Node],
    query: &str,
    wants_tests: bool,
) -> HashMap<String, f64> {
    let mut q_set: Vec<String> = Vec::new();
    let mut seen_q: HashSet<String> = HashSet::new();
    for raw in query.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
        let low = raw.to_ascii_lowercase();
        if low.len() >= 2 && !STOP_WORDS.contains(&low.as_str()) && seen_q.insert(low.clone()) {
            q_set.push(low);
        }
    }
    if q_set.is_empty() {
        return HashMap::new();
    }

    let mut paths: Vec<String> = Vec::new();
    let mut seen_p: HashSet<&str> = HashSet::new();
    for n in nodes {
        if !n.path.is_empty()
            && seen_p.insert(n.path.as_str())
            && (wants_tests || !is_test_or_non_prod_path(&n.path))
        {
            paths.push(n.path.clone());
        }
    }

    let qlookup: HashMap<&str, usize> = q_set
        .iter()
        .enumerate()
        .map(|(i, s)| (s.as_str(), i))
        .collect();
    let qlen = q_set.len();
    let mut df = vec![0usize; qlen];
    let mut file_entries: Vec<(String, Vec<u32>, usize)> = Vec::new();
    let mut total_dl = 0usize;
    let mut scanned_docs = 0usize;

    for rel in paths {
        let full = tree.join(&rel);
        let Ok(meta) = std::fs::metadata(&full) else { continue };
        if meta.len() > 512 * 1024 {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&full) else { continue };
        scanned_docs += 1;
        let mut counts = vec![0u32; qlen];
        let mut dl = 0usize;
        let mut matched = false;
        let mut scan = |chunk: &str, weight: u32| {
            for w in chunk.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
                if w.is_empty() {
                    continue;
                }
                dl += weight as usize;
                let low = w.to_ascii_lowercase();
                if let Some(&idx) = qlookup.get(low.as_str()) {
                    counts[idx] += weight;
                    matched = true;
                }
            }
        };
        // Weight path stems higher (BM25F style) so explicit module/file names rank above body mentions.
        scan(&rel, 3);
        scan(&raw, 1);
        total_dl += dl.max(1);
        if matched {
            for (qi, &c) in counts.iter().enumerate() {
                if c > 0 {
                    df[qi] += 1;
                }
            }
            file_entries.push((rel, counts, dl.max(1)));
        }
    }

    let n_docs = scanned_docs.max(1) as f64;
    let avg_dl = (total_dl as f64 / n_docs).max(1.0);
    let k1 = 1.2_f64;
    let b = 0.75_f64;
    let mut out = HashMap::with_capacity(file_entries.len());
    for (rel, counts, dl) in file_entries {
        let mut score = 0.0_f64;
        for (qi, &c) in counts.iter().enumerate() {
            if c > 0 {
                let idf = ((n_docs - df[qi] as f64 + 0.5) / (df[qi] as f64 + 0.5) + 1.0).ln().max(0.1);
                let tf = c as f64;
                score += idf * (tf * (k1 + 1.0)) / (tf + k1 * (1.0 - b + b * (dl as f64 / avg_dl)));
            }
        }
        out.insert(rel, score);
    }
    out
}

fn centrality_score(node: &Node, in_degree: usize, out_degree: usize) -> f64 {
    let degree_boost = ((in_degree as f64 * 1.4) + (out_degree as f64 * 0.4) + 1.0).ln();
    let exported_boost = if node.exported { 0.35 } else { 0.0 };
    let kind_boost = match node.kind {
        NodeKind::Function | NodeKind::Method => 0.85,
        NodeKind::Type | NodeKind::Contract => 0.20,
        NodeKind::Class => 0.0,
        _ => 0.0,
    };
    (degree_boost * 0.4) + exported_boost + kind_boost
}

fn exact_match_bonus(node: &Node, lower_q: &str) -> f64 {
    if lower_q.is_empty() {
        return 0.0;
    }
    let name_l = node.name.to_ascii_lowercase();
    let id_l = node.id.to_ascii_lowercase();
    if id_l == lower_q || name_l == lower_q {
        12.0
    } else if id_l.ends_with(&format!("#{lower_q}")) || id_l.ends_with(&format!(".{lower_q}")) {
        10.0
    } else if name_l.starts_with(lower_q) {
        6.0
    } else if name_l.contains(lower_q) {
        3.0
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Confidence, EdgeKind, NodeStatus};

    fn sym(id: &str, name: &str, path: &str, sig: &str, doc: Option<&str>, exported: bool) -> Node {
        Node {
            id: id.into(),
            kind: NodeKind::Function,
            name: name.into(),
            path: path.into(),
            parent: None,
            span: [1, 10],
            sig: sig.into(),
            sig_hash: String::new(),
            body_hash: String::new(),
            exported,
            doc: doc.map(str::to_string),
            anchors: None,
            owner: None,
            status: NodeStatus::Built,
        }
    }

    #[test]
    fn tokenizer_splits_camel_snake_and_keeps_whole_identifiers() {
        let terms = tokenize_terms("verifyJwtSessionToken / auth_handler::check_token");
        assert!(terms.contains(&"verifyjwtsessiontoken".to_string()), "{terms:?}");
        assert!(terms.contains(&"verify".to_string()), "{terms:?}");
        assert!(terms.contains(&"jwt".to_string()), "{terms:?}");
        assert!(terms.contains(&"session".to_string()), "{terms:?}");
        assert!(terms.contains(&"token".to_string()), "{terms:?}");
        assert!(terms.contains(&"auth".to_string()), "{terms:?}");
        assert!(terms.contains(&"handler".to_string()), "{terms:?}");
    }

    #[test]
    fn hybrid_search_ranks_conceptual_and_identifier_matches_above_unrelated_nodes() {
        let nodes = vec![
            sym(
                "ts:src/auth/jwt.ts#verifyJwtSession",
                "verifyJwtSession",
                "src/auth/jwt.ts",
                "export function verifyJwtSession(header: string): Session",
                Some("Validate bearer JWT session claims and expiry"),
                true,
            ),
            sym(
                "ts:src/db/pool.ts#connectPool",
                "connectPool",
                "src/db/pool.ts",
                "export function connectPool(dsn: string): Pool",
                Some("Open PostgreSQL connection pool"),
                true,
            ),
            sym(
                "ts:tests/auth.test.ts#testVerifyJwtSession",
                "testVerifyJwtSession",
                "tests/auth.test.ts",
                "function testVerifyJwtSession(): void",
                None,
                false,
            ),
        ];
        let edges = vec![Edge {
            from: "ts:tests/auth.test.ts#testVerifyJwtSession".into(),
            to: "ts:src/auth/jwt.ts#verifyJwtSession".into(),
            kind: EdgeKind::Calls,
            conf: Confidence::Import,
        }];

        let res = hybrid_search(&nodes, &edges, "authenticate jwt token expiry", 5, false);
        assert!(!res.hits.is_empty());
        assert_eq!(res.hits[0].node.id, "ts:src/auth/jwt.ts#verifyJwtSession");
        assert!(res.hits[0].vector > 0.0);
        assert!(res.hits[0].bm25 > 0.0);
    }

    #[test]
    fn ablation_config_and_test_target_filter_work() {
        assert!(!query_explicitly_targets_tests("Flask routes test_subdomain_blueprint fail"));
        assert!(!query_explicitly_targets_tests("pytest skip module level skip_module"));
        assert!(query_explicitly_targets_tests("fix tests/test_blueprints.py failure"));
        assert!(query_explicitly_targets_tests("check router_test.go timeout"));

        let no_anc = SearchConfig::from_ablation("no_anchors");
        assert!(no_anc.use_ast && !no_anc.use_anchors && no_anc.use_trigram && no_anc.use_graph);
        let bm25_only = SearchConfig::from_ablation("bm25_only");
        assert!(bm25_only.use_file_bm25 && !bm25_only.use_ast && !bm25_only.use_anchors);

        let py_file = Node {
            id: "py:src/app.py".into(),
            kind: NodeKind::File,
            name: "app.py".into(),
            path: "src/app.py".into(),
            parent: None,
            span: [1, 1],
            sig: String::new(),
            sig_hash: String::new(),
            body_hash: String::new(),
            exported: false,
            doc: None,
            anchors: None,
            owner: None,
            status: NodeStatus::Built,
        };
        let rs_file = Node {
            id: "rs:src/lib.rs".into(),
            kind: NodeKind::File,
            name: "lib.rs".into(),
            path: "src/lib.rs".into(),
            ..py_file.clone()
        };
        let py_cfg = SearchConfig::for_auto_language(&[py_file]);
        assert!(py_cfg.use_ast && py_cfg.use_anchors && !py_cfg.use_trigram && py_cfg.use_graph);
        let rs_cfg = SearchConfig::for_auto_language(&[rs_file]);
        assert!(rs_cfg.use_ast && !rs_cfg.use_anchors && !rs_cfg.use_trigram && !rs_cfg.use_graph);
    }
}
