//! Local `.flow` code-graph MCP extension (`flow_query`).
//!
//! Kept separate from [`crate::web_access::WebTools`] so local graph queries do not
//! live inside the web/SSRF module.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant};

use crate::live::Live;
use crate::web_access::{WebRole, mcp_err, mcp_ok};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowSchemaMode {
    Slim,
    Verbose,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowAblationPolicy {
    Auto,
    Fixed(String),
}

struct CachedGraph {
    root: PathBuf,
    mtime: Option<SystemTime>,
    last_fresh_check: Option<SystemTime>,
    nodes: Arc<Vec<tm_flow::Node>>,
    edges: Arc<Vec<tm_flow::Edge>>,
}

/// Daemon MCP extension exposing `flow_query` against the active repository tree's `.flow/` graph.
pub struct FlowTools {
    flow_root: RwLock<PathBuf>,
    live: Arc<Live>,
    schema_mode: FlowSchemaMode,
    ablation: FlowAblationPolicy,
    cache: Arc<RwLock<Option<CachedGraph>>>,
}

impl FlowTools {
    pub fn new(project: PathBuf, live: Arc<Live>) -> Arc<Self> {
        Self::with_options(project, live, FlowSchemaMode::Slim, FlowAblationPolicy::Auto)
    }

    pub fn with_options(
        project: PathBuf,
        live: Arc<Live>,
        schema_mode: FlowSchemaMode,
        ablation: FlowAblationPolicy,
    ) -> Arc<Self> {
        Arc::new(Self {
            flow_root: RwLock::new(project),
            live,
            schema_mode,
            ablation,
            cache: Arc::new(RwLock::new(None)),
        })
    }

    /// Update the active tree root used by `flow_query` (e.g. the run's branch worktree).
    pub fn set_flow_root(&self, root: PathBuf) {
        *self.flow_root.write().unwrap() = root;
        *self.cache.write().unwrap() = None;
    }

    /// Serialized schema byte size for tool-overhead accounting.
    pub fn schema_bytes(&self, grant: &Grant) -> usize {
        serde_json::to_vec(&self.tools(grant))
            .map(|v| v.len())
            .unwrap_or(0)
    }

    fn sqlite_mtime(dir: &Path) -> Option<SystemTime> {
        std::fs::metadata(dir.join(tm_flow::FLOW_DIR).join("index.sqlite"))
            .and_then(|m| m.modified())
            .ok()
    }

    #[allow(clippy::type_complexity)]
    fn load_graph_cached(
        cache: &Arc<RwLock<Option<CachedGraph>>>,
        root: &Path,
    ) -> anyhow::Result<(Arc<Vec<tm_flow::Node>>, Arc<Vec<tm_flow::Edge>>)> {
        if !root.join(tm_flow::FLOW_DIR).is_dir() {
            let _ = tm_flow::build(root);
        }
        let should_probe = {
            let guard = cache.read().unwrap();
            guard.as_ref().is_none_or(|c| {
                c.root != root
                    || c.last_fresh_check
                        .and_then(|t| t.elapsed().ok())
                        .is_none_or(|d| d >= std::time::Duration::from_secs(1))
            })
        };
        if should_probe {
            let _ = tm_flow::ensure_fresh_fast(root);
        }
        let cur_mtime = Self::sqlite_mtime(root);
        {
            let mut guard = cache.write().unwrap();
            if let Some(c) = guard.as_mut()
                && c.root == root
                && c.mtime == cur_mtime
            {
                if should_probe {
                    c.last_fresh_check = Some(SystemTime::now());
                }
                return Ok((c.nodes.clone(), c.edges.clone()));
            }
        }
        let db = tm_flow::FlowDb::open_or_rebuild(root)?;
        let nodes = Arc::new(db.all_nodes()?);
        let edges = Arc::new(db.all_edges()?);
        let updated_mtime = Self::sqlite_mtime(root);
        *cache.write().unwrap() = Some(CachedGraph {
            root: root.to_path_buf(),
            mtime: updated_mtime,
            last_fresh_check: Some(SystemTime::now()),
            nodes: nodes.clone(),
            edges: edges.clone(),
        });
        Ok((nodes, edges))
    }

    async fn handle_flow_query(&self, grant: &Grant, args: &Value) -> Value {
        let agent = WebRole::agent_tag(grant);
        let raw_op = args["op"].as_str().unwrap_or("").trim();
        let op = if raw_op.is_empty() && args.get("queries").and_then(Value::as_array).is_some() {
            "batch".to_string()
        } else {
            raw_op.to_string()
        };
        if op.is_empty() {
            return mcp_err(
                "flow_query requires `op`: one of `smart_context`, `locate`, `search`, `find`, `node`, `neighbors`, `source`, `impact`, `taint`, or `batch` (with `queries`).",
            );
        }
        let batch_len = args.get("queries").and_then(Value::as_array).map(Vec::len);
        let root = self.flow_root.read().unwrap().clone();
        let args_owned = args.clone();
        let op_for_task = op.clone();
        let cache = self.cache.clone();
        let ablation_policy = self.ablation.clone();
        let result = tokio::task::spawn_blocking(move || -> anyhow::Result<tm_flow::QueryOutput> {
            let (nodes, edges) = Self::load_graph_cached(&cache, &root)?;
            match op_for_task.as_str() {
                "locate" => {
                    let query = args_owned["query"].as_str().unwrap_or("").trim();
                    if query.is_empty() {
                        anyhow::bail!("locate requires `query`");
                    }
                    let limit = args_owned["limit"]
                        .as_u64()
                        .map(|n| (n as usize).clamp(1, 30))
                        .unwrap_or(10);
                    let policy_spec = args_owned
                        .get("ablation")
                        .and_then(|v| v.as_str())
                        .map(str::trim);
                    let cfg = match policy_spec {
                        Some("auto") => tm_flow::SearchConfig::for_auto_language(&nodes),
                        Some(spec) => tm_flow::SearchConfig::from_ablation(spec),
                        None => match &ablation_policy {
                            FlowAblationPolicy::Auto => {
                                tm_flow::SearchConfig::for_auto_language(&nodes)
                            }
                            FlowAblationPolicy::Fixed(s) => tm_flow::SearchConfig::from_ablation(s),
                        },
                    };
                    let files = tm_flow::hybrid_locate_files_in_tree_with_config(
                        &root, &nodes, &edges, query, limit, cfg,
                    );
                    let mut text = format!("locate `{query}` ({} files):\n", files.len());
                    for f in &files {
                        let _ = writeln!(
                            text,
                            "- {} (score={:.2}, hits={}, top={})",
                            f.path,
                            f.score,
                            f.hit_count,
                            f.top_symbols.join(", ")
                        );
                    }
                    Ok(tm_flow::QueryOutput {
                        json: serde_json::to_value(&files)?,
                        text,
                    })
                }
                "smart_context" => {
                    let query = args_owned["query"]
                        .as_str()
                        .or_else(|| args_owned["id"].as_str())
                        .unwrap_or("")
                        .trim();
                    if query.is_empty() {
                        anyhow::bail!("smart_context requires `query` or `id`");
                    }
                    let budget = args_owned["budget"]
                        .as_u64()
                        .map(|n| n as usize)
                        .unwrap_or(tm_flow::DEFAULT_SMART_CONTEXT_BUDGET);
                    let depth = args_owned["depth"].as_u64().map(|n| n as usize).unwrap_or(2);
                    let include_tests = args_owned["include_tests"].as_bool().unwrap_or(true);
                    let signatures_only = args_owned["signatures_only"].as_bool().unwrap_or(false);
                    let (res, text) = tm_flow::smart_context_with_options(
                        &root,
                        &nodes,
                        &edges,
                        query,
                        budget,
                        depth,
                        include_tests,
                        signatures_only,
                        &[],
                    )?;
                    Ok(tm_flow::QueryOutput {
                        json: serde_json::to_value(&res)?,
                        text,
                    })
                }
                "search" => {
                    let query = args_owned["query"].as_str().unwrap_or("");
                    let limit = args_owned["limit"].as_u64().map(|n| n as usize).unwrap_or(20);
                    let name = root
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("workspace");
                    let (res, text) = tm_flow::federated_search_graphs(
                        &[(name, nodes.as_slice(), edges.as_slice())],
                        query,
                        limit,
                    )?;
                    Ok(tm_flow::QueryOutput {
                        json: serde_json::to_value(&res)?,
                        text,
                    })
                }
                "impact" | "blast_radius" => {
                    let target = args_owned["target"]
                        .as_str()
                        .or_else(|| args_owned["id"].as_str())
                        .or_else(|| args_owned["query"].as_str())
                        .unwrap_or("")
                        .trim();
                    if target.is_empty() {
                        anyhow::bail!("impact requires `target` or `id`");
                    }
                    let depth = args_owned["depth"]
                        .as_u64()
                        .or_else(|| args_owned["k"].as_u64())
                        .map(|n| n as usize)
                        .unwrap_or(3);
                    let limit = args_owned["limit"].as_u64().map(|n| n as usize).unwrap_or(40);
                    let (res, text) =
                        tm_flow::blast_radius_with_graph(&nodes, &edges, target, depth, limit)?;
                    Ok(tm_flow::QueryOutput {
                        json: serde_json::to_value(&res)?,
                        text,
                    })
                }
                "taint" => {
                    let target = args_owned["target"]
                        .as_str()
                        .or_else(|| args_owned["id"].as_str())
                        .or_else(|| args_owned["query"].as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let depth = args_owned["depth"]
                        .as_u64()
                        .or_else(|| args_owned["k"].as_u64())
                        .map(|n| n as usize)
                        .unwrap_or(4);
                    let (res, text) =
                        tm_flow::trace_taint_with_graph(&root, &nodes, &edges, target, depth)?;
                    Ok(tm_flow::QueryOutput {
                        json: serde_json::to_value(&res)?,
                        text,
                    })
                }
                "path" => {
                    let from = args_owned["from"].as_str().unwrap_or("").trim();
                    let to = args_owned["to"].as_str().unwrap_or("").trim();
                    let depth = args_owned["depth"]
                        .as_u64()
                        .or_else(|| args_owned["k"].as_u64())
                        .map(|n| n as usize)
                        .unwrap_or(5);
                    let (chain, text) = tm_flow::trace_path_with_graph(&nodes, &edges, from, to, depth)?;
                    Ok(tm_flow::QueryOutput {
                        json: json!({ "from": from, "to": to, "nodes": chain }),
                        text,
                    })
                }
                _ => tm_flow::execute_op(&root, &op_for_task, &args_owned),
            }
        })
        .await;

        match result {
            Ok(Ok(output)) => {
                let mut entry = json!({
                    "op": op,
                    "id": args.get("id").and_then(|v| v.as_str()),
                    "query": args.get("query").and_then(|v| v.as_str()),
                    "reply_bytes": output.text.len(),
                });
                if let Some(n) = batch_len {
                    entry["batch_len"] = json!(n);
                }
                self.live.push(&grant.run, &agent, "flow_query", entry);
                mcp_ok(&output.text)
            }
            Ok(Err(err)) => mcp_err(&format!("flow_query failed: {err:#}")),
            Err(err) => mcp_err(&format!("flow_query task failed: {err}")),
        }
    }
}

#[async_trait::async_trait]
impl Extension for FlowTools {
    fn tools(&self, _grant: &Grant) -> Vec<Value> {
        match self.schema_mode {
            FlowSchemaMode::Slim => vec![json!({
                "name": "flow_query",
                "description": "Query .flow code graph (locate|smart_context|search|find|node|neighbors|source|impact|taint|path|batch).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "op": { "type": "string" },
                        "query": { "type": "string" },
                        "id": { "type": "string" },
                        "ids": { "type": "array", "items": { "type": "string" } },
                        "target": { "type": "string" },
                        "from": { "type": "string" },
                        "to": { "type": "string" },
                        "signatures_only": { "type": "boolean" },
                        "budget": { "type": "integer" },
                        "limit": { "type": "integer" },
                        "queries": { "type": "array", "items": { "type": "object" } }
                    }
                }
            })],
            FlowSchemaMode::Verbose => vec![json!({
                "name": "flow_query",
                "description": "Query the deterministic local .flow AST/call/import/inheritance/test code knowledge graph before opening full files on disk. Recommended workflow: call op='locate' with error keywords, class names, or failing symbols to rank top candidate files, then call op='smart_context' to assemble token-budgeted focus bodies alongside 1-hop callers, callees, class bases, contracts, and linked unit tests, or use op='find'/'node'/'neighbors'/'source'/'impact'/'taint'/'batch' to drill into individual node IDs cleanly without reading unrelated files.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "op": {
                            "type": "string",
                            "enum": ["smart_context", "locate", "search", "find", "node", "neighbors", "source", "impact", "blast_radius", "taint", "path", "batch"],
                            "description": "Operation to run against .flow: 'locate' ranks repository files via field-weighted AST BM25F + whole-token file BM25; 'smart_context' returns token-budgeted focus source slices + 1-hop dependencies; 'search' returns top hybrid symbol hits; 'find' looks up symbol IDs by exact/prefix match; 'node' inspects one symbol; 'neighbors' traverses k-hop edges; 'source' reads exact span lines for id/ids; 'impact'/'blast_radius' traces reverse transitive callers and affected tests; 'taint' traces static source-to-sink chains; 'path' finds shortest call/import/endpoint path between two symbols; 'batch' executes multiple sub-ops in a single round-trip."
                        },
                        "query": { "type": "string", "description": "Natural-language issue description, stack-trace identifier, symbol name, or path pattern used by smart_context, locate, search, find, impact, or taint." },
                        "target": { "type": "string", "description": "Canonical node ID (e.g. py:pkg/mod.py#Class.method), symbol name, or relative file path targeted by impact, blast_radius, or taint analysis." },
                        "from": { "type": "string", "description": "Source symbol/file query for op='path'." },
                        "to": { "type": "string", "description": "Destination symbol/file query for op='path'." },
                        "signatures_only": { "type": "boolean", "description": "When true in smart_context, emit concise signatures + spans instead of full bodies." },
                        "id": { "type": "string", "description": "Exact canonical .flow node ID used by node, neighbors, source, smart_context, or impact." },
                        "ids": { "type": "array", "items": { "type": "string" }, "description": "List of exact .flow node IDs to fetch atomically in one source call without full-file reads." },
                        "queries": { "type": "array", "items": { "type": "object" }, "description": "Array of sub-operation objects (each containing op and its parameters) to run sequentially in one batched MCP call." },
                        "budget": { "type": "integer", "description": "Character budget controlling total sliced context size for smart_context (default 4800 chars, roughly 1100 tokens)." },
                        "depth": { "type": "integer", "description": "Maximum graph traversal hop depth for smart_context (1-2), impact (default 3), or taint analysis (default 4)." },
                        "include_tests": { "type": "boolean", "description": "Whether smart_context should include 1-hop linked unit tests alongside production dependencies (default true)." },
                        "workspaces": { "type": "array", "items": { "type": "string" }, "description": "Optional additional workspace paths to search during federated multi-repo queries." },
                        "k": { "type": "integer", "description": "Alias for traversal hop depth k in neighbors, impact, or taint operations." },
                        "kinds": { "type": "array", "items": { "type": "string" }, "description": "Edge kinds to follow in neighbors traversal: owns, imports, calls, inherits, implements, contract_of, tests." },
                        "dir": { "type": "string", "enum": ["both", "out", "in"], "description": "Traversal direction for neighbors edge queries ('out' callees, 'in' callers, 'both' bidirectional)." },
                        "limit": { "type": "integer", "description": "Maximum number of ranked files or symbols to return from locate, search, find, or impact." }
                    }
                }
            })],
        }
    }

    async fn call(&self, grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        match tm_dictionary::strip_dict_prefix(name) {
            "flow_query" => Some(self.handle_flow_query(grant, args).await),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::FileStore;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_project(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tm-flow-tools-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn flow_query_mcp_tool_serves_find_node_neighbors_source_with_caps_for_all_roles() {
        let dir = temp_project("flow-query");
        std::fs::create_dir_all(dir.join("pkg")).unwrap();
        std::fs::write(
            dir.join("pkg/store.py"),
            "class Store:\n    \"\"\"Persists items.\"\"\"\n    def put(self, key: str) -> None:\n        pass\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("pkg/app.py"),
            "from pkg.store import Store\n\ndef handle(s: Store) -> None:\n    \"\"\"Handle request.\"\"\"\n    s.put('k')\n",
        )
        .unwrap();
        tm_flow::build(&dir).unwrap();

        let store = Arc::new(FileStore::in_project(&dir));
        let live = Arc::new(Live::new(store));
        let tools = FlowTools::new(dir.clone(), live);

        let worker = Grant { run: "r-fq".into(), page: "app".into(), unit: String::new() };
        let reviewer = Grant { run: "r-fq".into(), page: "reviewer".into(), unit: String::new() };
        for g in [&worker, &reviewer] {
            let listed = tools.tools(g);
            let names: Vec<&str> = listed.iter().filter_map(|t| t["name"].as_str()).collect();
            assert_eq!(names, vec!["flow_query"], "FlowTools must expose only flow_query for {:?}", g.page);
        }

        let found = tools
            .call(&reviewer, "flow_query", &json!({ "op": "find", "query": "handle" }))
            .await
            .unwrap();
        assert_eq!(found["isError"], false, "{found}");
        let ftext = found["content"][0]["text"].as_str().unwrap();
        assert!(ftext.contains("py:pkg/app.py#handle"), "{ftext}");

        let node = tools
            .call(&worker, "mcp_dictionary_flow_query", &json!({ "op": "node", "id": "py:pkg/app.py#handle" }))
            .await
            .unwrap();
        assert_eq!(node["isError"], false, "{node}");
        let ntext = node["content"][0]["text"].as_str().unwrap();
        assert!(ntext.contains("py:pkg/store.py#Store.put"), "{ntext}");

        let nbrs = tools
            .call(&worker, "flow_query", &json!({ "op": "neighbors", "id": "py:pkg/app.py#handle", "k": 1, "kinds": ["calls"], "dir": "out" }))
            .await
            .unwrap();
        assert_eq!(nbrs["isError"], false, "{nbrs}");
        assert!(nbrs["content"][0]["text"].as_str().unwrap().contains("Store.put"));

        let src = tools
            .call(&reviewer, "flow_query", &json!({ "op": "source", "id": "py:pkg/store.py#Store.put" }))
            .await
            .unwrap();
        assert_eq!(src["isError"], false, "{src}");
        let stext = src["content"][0]["text"].as_str().unwrap();
        assert!(stext.contains("def put(self, key: str)"), "{stext}");
        assert!(!stext.contains("class Store:"), "source must slice only the node span: {stext}");
        assert!(stext.len() <= tm_flow::MAX_QUERY_CHARS);

        // Batched op runs multiple queries in a single MCP call (both explicit op='batch' and omitted op).
        let batched = tools
            .call(
                &worker,
                "flow_query",
                &json!({
                    "queries": [
                        { "op": "find", "query": "Store" },
                        { "op": "source", "id": "py:pkg/app.py#handle" }
                    ]
                }),
            )
            .await
            .unwrap();
        assert_eq!(batched["isError"], false, "{batched}");
        let btext = batched["content"][0]["text"].as_str().unwrap();
        assert!(btext.contains("py:pkg/store.py#Store"), "{btext}");
        assert!(btext.contains("s.put('k')"), "batched source must preserve full body: {btext}");

        // Advanced retrieval ops: smart_context, search, impact, taint.
        let smart = tools
            .call(&worker, "flow_query", &json!({ "op": "smart_context", "query": "handle request" }))
            .await
            .unwrap();
        assert_eq!(smart["isError"], false, "{smart}");
        let smart_text = smart["content"][0]["text"].as_str().unwrap();
        assert!(smart_text.contains("def handle"), "{smart_text}");
        assert!(smart_text.contains("-- tokens:"), "{smart_text}");

        let impact = tools
            .call(&reviewer, "flow_query", &json!({ "op": "impact", "target": "py:pkg/store.py#Store.put" }))
            .await
            .unwrap();
        assert_eq!(impact["isError"], false, "{impact}");
        assert!(impact["content"][0]["text"].as_str().unwrap().contains("handle"));

        // Non-flow tools return None so other MCP extensions handle them.
        assert!(tools.call(&worker, "docs", &json!({ "package": "foo" })).await.is_none());

        let verbose = FlowTools::with_options(
            dir.clone(),
            Arc::new(Live::new(Arc::new(FileStore::in_project(&dir)))),
            FlowSchemaMode::Verbose,
            FlowAblationPolicy::Auto,
        );
        assert!(verbose.schema_bytes(&worker) > tools.schema_bytes(&worker) * 3);
        let loc = tools
            .call(&worker, "flow_query", &json!({ "op": "locate", "query": "handle Store put" }))
            .await
            .unwrap();
        assert_eq!(loc["isError"], false, "{loc}");
        assert!(loc["content"][0]["text"].as_str().unwrap().contains("pkg/app.py"), "{loc}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
