//! `.flow` — deterministic, parser-built code knowledge graph for Taskmaster.
//!
//! Stores one sorted, deterministic JSON shard per source file under `.flow/files/<path>.json`,
//! graph metadata in `.flow/meta.json`, planner seeds in `.flow/plan.json`, verified test
//! environment facts in `.flow/env.json`, and a derived gitignored SQLite index at
//! `.flow/index.sqlite`.

pub mod env;
pub mod eval;
pub mod mcp;
pub mod model;
pub mod parse;
pub mod query;
pub mod render;
pub mod resolve;
pub mod retrieval;
pub mod search;
pub mod store;
pub mod update;

pub use env::{EnvFacts, read_env, read_env_file, write_env, write_env_file};
pub use eval::{
    FullBenchReport, MethodStats, RetrievalCase, SuiteEvalReport, bench_real_repo,
    format_bench_markdown, run_full_benchmark,
};
pub use model::{
    BUILDER_VERSION, Confidence, Edge, EdgeKind, FLOW_DIR, FLOW_GITIGNORE_CONTENT, Meta, Node,
    NodeKind, NodeStatus, PlanSeed, SCHEMA_VERSION, Shard, UnitSeed, body_hash, file_node_id,
    git_blob_sha, is_flow_path, lang_prefix, sig_hash, symbol_node_id, unit_node_id,
};
pub use query::{
    Direction, EdgeView, FindResult, FlowQuery, MAX_BATCH_CHARS, MAX_BATCH_QUERIES,
    MAX_QUERY_CHARS, MAX_QUERY_NODES, NeighborsResult, NodeDetail, QueryOutput, SourceSlice,
    execute_batch, execute_op, read_node_source_slice,
};
pub use render::{
    BROWNFIELD_UNIT_MAP_BUDGET, DEFAULT_UNIT_MAP_BUDGET, PLANNER_REPO_SUMMARY_BUDGET,
    REPAIR_UNIT_MAP_BUDGET, is_integrator_unit, preinjected_context, repo_summary, unit_map,
};
pub use retrieval::{
    ContextRelation, DEFAULT_SMART_CONTEXT_BUDGET, FederatedHit, ImpactResult, ImpactedNode,
    MAX_SMART_CONTEXT_BUDGET, SmartContextResult, SmartContextSlice, TaintFinding, TaintResult,
    TokenSavings, blast_radius, blast_radius_with_graph, federated_search,
    federated_search_graphs, smart_context, smart_context_with_graph,
    smart_context_with_options, trace_path_with_graph, trace_taint, trace_taint_with_graph,
};
pub use search::{
    FileHit, SearchConfig, SearchHit, SearchResult, detect_dominant_language, embed_text,
    hybrid_locate_files, hybrid_locate_files_in_tree, hybrid_locate_files_in_tree_with_config,
    hybrid_search, hybrid_search_with_config, tokenize_terms,
};
pub use store::FlowDb;
pub use update::{
    BuildReport, SeedReport, UpdateReport, build, discover_source_files, ensure_fresh,
    ensure_fresh_fast, seed_from_plan, update_files, verify_all,
};
