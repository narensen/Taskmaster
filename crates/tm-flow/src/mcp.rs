//! Standalone Model Context Protocol (MCP) stdio JSON-RPC 2.0 server for `tm-flow`.
//!
//! Keeps `.flow/index.sqlite` node/edge graphs cached in memory across JSON-RPC calls (refreshing
//! automatically when `.flow/index.sqlite` mtime changes or on `flow_reindex`) so warm MCP calls
//! avoid per-request SQLite deserialization overhead:
//!   `tm-flow mcp <dir> [--workspace <extra-dir>]...`

use std::fmt::Write as _;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::{Value, json};

use crate::model::{Edge, FLOW_DIR, Node};
use crate::query::{MAX_QUERY_CHARS, execute_op, read_node_source_slice};
use crate::retrieval::{
    DEFAULT_SMART_CONTEXT_BUDGET, blast_radius_with_graph, federated_search_graphs,
    trace_taint_with_graph,
};
use crate::search::{SearchConfig, hybrid_locate_files_in_tree_with_config};
use crate::store::FlowDb;
use crate::update::build;

struct CachedWorkspace {
    dir: PathBuf,
    label: String,
    index_mtime: Option<SystemTime>,
    last_fresh_check: Option<SystemTime>,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
}

impl CachedWorkspace {
    fn sqlite_mtime(dir: &Path) -> Option<SystemTime> {
        std::fs::metadata(dir.join(FLOW_DIR).join("index.sqlite"))
            .and_then(|m| m.modified())
            .ok()
    }

    fn load(dir: PathBuf) -> anyhow::Result<Self> {
        if !dir.join(FLOW_DIR).is_dir() {
            let _ = build(&dir);
        }
        let db = FlowDb::open_or_rebuild(&dir)?;
        let nodes = db.all_nodes()?;
        let edges = db.all_edges()?;
        let label = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace")
            .to_string();
        Ok(Self {
            index_mtime: Self::sqlite_mtime(&dir),
            last_fresh_check: Some(SystemTime::now()),
            dir,
            label,
            nodes,
            edges,
        })
    }

    fn refresh_if_changed(&mut self) -> anyhow::Result<()> {
        let should_probe = self
            .last_fresh_check
            .and_then(|t| t.elapsed().ok())
            .is_none_or(|d| d >= std::time::Duration::from_secs(1));
        if should_probe {
            let _ = crate::update::ensure_fresh_fast(&self.dir);
            self.last_fresh_check = Some(SystemTime::now());
        }
        let cur = Self::sqlite_mtime(&self.dir);
        if cur != self.index_mtime {
            let db = FlowDb::open_or_rebuild(&self.dir)?;
            self.nodes = db.all_nodes()?;
            self.edges = db.all_edges()?;
            self.index_mtime = Self::sqlite_mtime(&self.dir);
        }
        Ok(())
    }

    fn force_reindex(&mut self) -> anyhow::Result<crate::update::BuildReport> {
        let report = build(&self.dir)?;
        let db = FlowDb::open_or_rebuild(&self.dir)?;
        self.nodes = db.all_nodes()?;
        self.edges = db.all_edges()?;
        self.index_mtime = Self::sqlite_mtime(&self.dir);
        Ok(report)
    }
}

/// Run a newline-delimited JSON-RPC 2.0 MCP server on stdin/stdout until EOF.
pub fn serve_stdio(primary: &Path, extra_workspaces: &[PathBuf]) -> anyhow::Result<()> {
    let mut cache = vec![CachedWorkspace::load(primary.to_path_buf())?];
    for ws in extra_workspaces {
        cache.push(CachedWorkspace::load(ws.clone())?);
    }

    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("invalid JSON: {err}") }
                });
                writeln!(out, "{resp}")?;
                out.flush()?;
                continue;
            }
        };

        let id = req.get("id").cloned();
        let method = req["method"].as_str().unwrap_or("");
        if id.is_none() || method.starts_with("notifications/") {
            continue;
        }
        let id = id.unwrap();
        let resp = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": {
                        "name": "tm-flow",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                }
            }),
            "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": tool_definitions() }
            }),
            "tools/call" => {
                let name = req["params"]["name"].as_str().unwrap_or("");
                let args = &req["params"]["arguments"];
                let result = call_tool(&mut cache, name, args);
                json!({ "jsonrpc": "2.0", "id": id, "result": result })
            }
            other => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("method not found: {other}") }
            }),
        };
        writeln!(out, "{resp}")?;
        out.flush()?;
    }
    Ok(())
}

/// Return slim MCP tool schemas exposed by `tm-flow mcp`.
pub fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "smart_context",
            "description": "Token-budgeted AST slice + 1-hop callers, callees, types, and tests.",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string" },
                    "budget": { "type": "integer" },
                    "depth": { "type": "integer" },
                    "include_tests": { "type": "boolean" }
                }
            }
        }),
        json!({
            "name": "flow_locate",
            "description": "Rank repository files for an issue or query (supports ablation='bm25_ast'|'all').",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer" },
                    "ablation": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "flow_search",
            "description": "Hybrid BM25F + trigram + graph centrality symbol search.",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer" }
                }
            }
        }),
        json!({
            "name": "flow_impact",
            "description": "Reverse transitive callers, entrypoints, and affected tests for a symbol or file.",
            "inputSchema": {
                "type": "object",
                "required": ["target"],
                "properties": {
                    "target": { "type": "string" },
                    "depth": { "type": "integer" },
                    "limit": { "type": "integer" }
                }
            }
        }),
        json!({
            "name": "flow_taint",
            "description": "Static source-to-sink call-chain taint trace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string" },
                    "depth": { "type": "integer" }
                }
            }
        }),
        json!({
            "name": "flow_path",
            "description": "Shortest call, import, or HTTP endpoint path between two symbols or files.",
            "inputSchema": {
                "type": "object",
                "required": ["from", "to"],
                "properties": {
                    "from": { "type": "string" },
                    "to": { "type": "string" },
                    "depth": { "type": "integer" }
                }
            }
        }),
        json!({
            "name": "flow_source",
            "description": "Exact AST line span of symbol ID(s).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "ids": { "type": "array", "items": { "type": "string" } }
                }
            }
        }),
        json!({
            "name": "flow_reindex",
            "description": "Incrementally refresh the local .flow index.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
    ]
}

fn call_tool(cache: &mut [CachedWorkspace], name: &str, args: &Value) -> Value {
    let outcome: anyhow::Result<String> = (|| {
        if name == "flow_reindex" {
            let mut lines = Vec::with_capacity(cache.len());
            for ws in cache.iter_mut() {
                let r = ws.force_reindex()?;
                lines.push(format!(
                    "Reindexed {}: {} files, {} nodes, {} edges (parsed {}, unchanged {})",
                    ws.dir.display(),
                    r.total_files,
                    r.total_nodes,
                    r.total_edges,
                    r.parsed.len(),
                    r.unchanged
                ));
            }
            return Ok(lines.join("\n"));
        }

        for ws in cache.iter_mut() {
            ws.refresh_if_changed()?;
        }

        let (primary, rest) = cache
            .split_first()
            .ok_or_else(|| anyhow::anyhow!("no primary workspace"))?;

        match name {
            "smart_context" => {
                let query = args["query"]
                    .as_str()
                    .or_else(|| args["id"].as_str())
                    .unwrap_or("")
                    .trim();
                if query.is_empty() {
                    anyhow::bail!("`query` is required");
                }
                let budget = args["budget"]
                    .as_u64()
                    .map(|n| n as usize)
                    .unwrap_or(DEFAULT_SMART_CONTEXT_BUDGET);
                let depth = args["depth"].as_u64().map(|n| n as usize).unwrap_or(2);
                let include_tests = args["include_tests"].as_bool().unwrap_or(true);
                let signatures_only = args["signatures_only"].as_bool().unwrap_or(false);
                let extra_refs: Vec<(&str, &[Node], &[Edge])> = rest
                    .iter()
                    .map(|w| (w.label.as_str(), w.nodes.as_slice(), w.edges.as_slice()))
                    .collect();
                crate::retrieval::smart_context_with_options(
                    &primary.dir,
                    &primary.nodes,
                    &primary.edges,
                    query,
                    budget,
                    depth,
                    include_tests,
                    signatures_only,
                    &extra_refs,
                )
                .map(|(_, text)| text)
            }
            "flow_locate" => {
                let query = args["query"].as_str().unwrap_or("").trim();
                if query.is_empty() {
                    anyhow::bail!("`query` is required");
                }
                let limit = args["limit"].as_u64().map(|n| n as usize).unwrap_or(10);
                let cfg = match args["ablation"].as_str().map(str::trim) {
                    Some("auto") | None => SearchConfig::for_auto_language(&primary.nodes),
                    Some(spec) => SearchConfig::from_ablation(spec),
                };
                let files = hybrid_locate_files_in_tree_with_config(
                    &primary.dir,
                    &primary.nodes,
                    &primary.edges,
                    query,
                    limit,
                    cfg,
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
                Ok(text)
            }
            "flow_search" => {
                let query = args["query"].as_str().unwrap_or("");
                let limit = args["limit"].as_u64().map(|n| n as usize).unwrap_or(20);
                let ws_refs: Vec<(&str, &[Node], &[Edge])> = cache
                    .iter()
                    .map(|w| (w.label.as_str(), w.nodes.as_slice(), w.edges.as_slice()))
                    .collect();
                federated_search_graphs(&ws_refs, query, limit).map(|(_, text)| text)
            }
            "flow_impact" => {
                let target = args["target"]
                    .as_str()
                    .or_else(|| args["id"].as_str())
                    .unwrap_or("")
                    .trim();
                if target.is_empty() {
                    anyhow::bail!("`target` is required");
                }
                let depth = args["depth"].as_u64().map(|n| n as usize).unwrap_or(3);
                let limit = args["limit"].as_u64().map(|n| n as usize).unwrap_or(40);
                blast_radius_with_graph(&primary.nodes, &primary.edges, target, depth, limit)
                    .map(|(_, text)| text)
            }
            "flow_taint" => {
                let target = args["target"].as_str().map(str::trim).filter(|s| !s.is_empty());
                let depth = args["depth"].as_u64().map(|n| n as usize).unwrap_or(4);
                trace_taint_with_graph(&primary.dir, &primary.nodes, &primary.edges, target, depth)
                    .map(|(_, text)| text)
            }
            "flow_path" => {
                let from = args["from"].as_str().unwrap_or("").trim();
                let to = args["to"].as_str().unwrap_or("").trim();
                let depth = args["depth"].as_u64().map(|n| n as usize).unwrap_or(5);
                crate::retrieval::trace_path_with_graph(&primary.nodes, &primary.edges, from, to, depth)
                    .map(|(_, text)| text)
            }
            "flow_source" => {
                if let Some(id) = args["id"].as_str()
                    && let Some(node) = primary.nodes.iter().find(|n| n.id == id)
                {
                    let slice = read_node_source_slice(&primary.dir, node)?;
                    let header = format!(
                        "{} ({}:{}-{})\n{}",
                        slice.id, slice.path, slice.span[0], slice.span[1], slice.code
                    );
                    let clipped = if header.len() > MAX_QUERY_CHARS {
                        header.chars().take(MAX_QUERY_CHARS).collect()
                    } else {
                        header
                    };
                    return Ok(clipped);
                }
                execute_op(&primary.dir, "source", args).map(|o| o.text)
            }
            other => anyhow::bail!("unknown tool `{other}`"),
        }
    })();

    match outcome {
        Ok(text) => json!({ "content": [{ "type": "text", "text": text }], "isError": false }),
        Err(err) => json!({ "content": [{ "type": "text", "text": format!("{err:#}") }], "isError": true }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_workspace_serves_locate_smart_context_and_reindexes_on_edit() {
        let root = std::env::temp_dir().join(format!(
            "tm_flow_mcp_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("src/widget.py"),
            "def compute_invoice_total(items):\n    return sum(i.price for i in items)\n",
        )
        .unwrap();

        let mut cache = vec![CachedWorkspace::load(root.clone()).unwrap()];
        let initial_mtime = cache[0].index_mtime;
        assert!(!cache[0].nodes.is_empty());

        let loc = call_tool(
            &mut cache,
            "flow_locate",
            &json!({ "query": "compute_invoice_total", "ablation": "bm25_ast", "limit": 5 }),
        );
        assert_eq!(loc["isError"], false);
        let loc_text = loc["content"][0]["text"].as_str().unwrap();
        assert!(loc_text.contains("src/widget.py"), "{loc_text}");

        let sc = call_tool(
            &mut cache,
            "smart_context",
            &json!({ "query": "compute_invoice_total", "budget": 400 }),
        );
        assert_eq!(sc["isError"], false);
        assert!(sc["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("compute_invoice_total"));
        assert_eq!(cache[0].index_mtime, initial_mtime);

        std::fs::write(
            root.join("src/widget.py"),
            "def compute_invoice_total(items):\n    return 0\n\ndef apply_voucher_discount(code):\n    return code.strip()\n",
        )
        .unwrap();
        let reidx = call_tool(&mut cache, "flow_reindex", &json!({}));
        assert_eq!(reidx["isError"], false);
        let loc2 = call_tool(
            &mut cache,
            "flow_locate",
            &json!({ "query": "apply_voucher_discount" }),
        );
        assert!(loc2["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("src/widget.py"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
