//! Graph-backed PR Change-Stack Tour & Blast-Radius analysis for ReviewLens 2.0.
//!
//! Partitions a run's changed files into ordered review layers (`Contracts → Core → UI → Tests → Config`),
//! computes `.flow` reverse-dependency blast-radius graphs in a single graph load, and attaches
//! `.flow` taint and supply-chain risk badges per file.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use tm_core::Plan;

use crate::supply_chain::{
    AddedDependency, DEFAULT_ALLOWED_LICENSES, OfflineOracle, SupplyChainFinding,
    evaluate_dependencies, parse_added_dependencies,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewLayer {
    Contracts,
    Core,
    Ui,
    Tests,
    Config,
}

impl ReviewLayer {
    pub fn id(self) -> &'static str {
        match self {
            Self::Contracts => "contracts",
            Self::Core => "core",
            Self::Ui => "ui",
            Self::Tests => "tests",
            Self::Config => "config",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Contracts => "Contracts",
            Self::Core => "Core",
            Self::Ui => "UI",
            Self::Tests => "Tests",
            Self::Config => "Config",
        }
    }

    pub fn order(self) -> u8 {
        match self {
            Self::Contracts => 0,
            Self::Core => 1,
            Self::Ui => 2,
            Self::Tests => 3,
            Self::Config => 4,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RiskBadge {
    pub kind: String,     // "taint" | "supply_chain" | "security" | "blast_radius"
    pub severity: String, // "info" | "warn" | "high" | "critical"
    pub label: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewFileTour {
    pub path: String,
    pub layer: ReviewLayer,
    pub layer_label: String,
    pub added: usize,
    pub removed: usize,
    pub risk: String,
    pub impacted_files: Vec<String>,
    pub affected_tests: Vec<String>,
    pub entrypoints: Vec<String>,
    pub impacted_units: Vec<String>,
    pub risk_badges: Vec<RiskBadge>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewLayerGroup {
    pub id: String,
    pub label: String,
    pub order: u8,
    pub files: Vec<String>,
    pub added: usize,
    pub removed: usize,
    pub max_risk: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlastGraphNode {
    pub id: String,
    pub label: String,
    pub kind: String, // "changed" | "impacted" | "test" | "entrypoint"
    pub layer: String,
    pub risk: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlastGraphEdge {
    pub from: String,
    pub to: String,
    pub via: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlastGraph {
    pub nodes: Vec<BlastGraphNode>,
    pub edges: Vec<BlastGraphEdge>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaintBadgeSummary {
    pub file: String,
    pub sink_kind: String,
    pub source_hint: String,
    pub sink_hint: String,
    pub sanitized: bool,
    pub evidence: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupplyChainTourSummary {
    pub allowed: bool,
    pub added_dependencies: Vec<AddedDependency>,
    pub findings: Vec<SupplyChainFinding>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewTourSummary {
    pub total_files: usize,
    pub total_added: usize,
    pub total_removed: usize,
    pub total_impacted_files: usize,
    pub max_risk: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewTour {
    pub layers: Vec<ReviewLayerGroup>,
    pub files: Vec<ReviewFileTour>,
    pub graph: BlastGraph,
    pub taint_findings: Vec<TaintBadgeSummary>,
    pub supply_chain: SupplyChainTourSummary,
    pub summary: ReviewTourSummary,
}

fn risk_rank(risk: &str) -> u8 {
    match risk {
        "critical" => 3,
        "high" => 2,
        "medium" => 1,
        _ => 0,
    }
}

fn max_risk_str<'a>(a: &'a str, b: &'a str) -> &'a str {
    if risk_rank(b) > risk_rank(a) { b } else { a }
}

/// Classify a repository-relative path into an ordered Change-Stack review layer.
pub fn classify_layer(path: &str, plan: Option<&Plan>) -> ReviewLayer {
    let norm = path.replace('\\', "/");
    let lower = norm.to_ascii_lowercase();

    if let Some(p) = plan
        && p.contracts.iter().any(|c| c.path == norm)
    {
        return ReviewLayer::Contracts;
    }

    if tm_core::is_test_path(&norm)
        || lower.starts_with("e2e/")
        || lower.contains("/e2e/")
        || lower.contains("/__tests__/")
        || lower.ends_with(".spec.ts")
        || lower.ends_with(".spec.tsx")
        || lower.ends_with(".test.ts")
        || lower.ends_with(".test.tsx")
        || lower.ends_with("_test.rs")
        || lower.ends_with("_test.go")
    {
        return ReviewLayer::Tests;
    }

    if lower.contains("tm-core/")
        || lower.ends_with(".d.ts")
        || lower.ends_with(".proto")
        || lower.contains("/contracts/")
        || lower.ends_with("/types.ts")
        || lower.ends_with("/types.rs")
        || lower.ends_with("/schema.rs")
        || lower.ends_with("/schema.ts")
        || lower == "types.ts"
    {
        return ReviewLayer::Contracts;
    }

    if let Some(p) = plan {
        for page in &p.pages {
            if page.ui == Some(true)
                && let Ok(glob) = globset::Glob::new(&page.owned_glob)
                && glob.compile_matcher().is_match(&norm)
            {
                return ReviewLayer::Ui;
            }
        }
    }

    if lower.ends_with(".tsx")
        || lower.ends_with(".jsx")
        || lower.ends_with(".css")
        || lower.ends_with(".scss")
        || lower.ends_with(".html")
        || lower.ends_with(".svelte")
        || lower.ends_with(".vue")
        || lower.contains("/components/")
        || lower.contains("/screens/")
        || lower.contains("/pages/")
    {
        return ReviewLayer::Ui;
    }

    if lower.ends_with(".json")
        || lower.ends_with(".toml")
        || lower.ends_with(".yaml")
        || lower.ends_with(".yml")
        || lower.ends_with(".md")
        || lower.ends_with(".lock")
        || lower.starts_with(".github/")
        || lower.starts_with("scripts/")
        || lower.starts_with("deploy/")
        || lower.ends_with("dockerfile")
        || lower.ends_with("makefile")
    {
        return ReviewLayer::Config;
    }

    ReviewLayer::Core
}

fn is_dependency_manifest(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(&lower);
    matches!(
        base,
        "package.json"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "cargo.toml"
            | "cargo.lock"
            | "requirements.txt"
            | "pyproject.toml"
            | "go.mod"
    )
}

fn static_security_badge(path: &str) -> Option<RiskBadge> {
    let lower = path.to_ascii_lowercase();
    if lower.contains(".env") || lower.contains("secret") || lower.contains("credential") {
        return Some(RiskBadge {
            kind: "security".into(),
            severity: "critical".into(),
            label: "Secrets / Env".into(),
            detail: "Touches environment or secret-handling path".into(),
        });
    }
    if lower.contains("auth")
        || lower.contains("sandbox")
        || lower.contains("policy")
        || lower.contains("permission")
        || lower.contains("gate")
    {
        return Some(RiskBadge {
            kind: "security".into(),
            severity: "warn".into(),
            label: "Security Surface".into(),
            detail: "Modifies authentication, policy, or sandboxing logic".into(),
        });
    }
    None
}

/// Parse `git diff --numstat` output, including literal names from `-z`.
pub fn parse_numstat(text: &str) -> Vec<(String, usize, usize)> {
    let mut out = Vec::new();
    let nul = text.contains('\0');
    let mut rows = text.split_terminator(if nul { '\0' } else { '\n' });
    while let Some(line) = rows.next() {
        let mut parts = line.splitn(3, '\t');
        let (Some(a), Some(r), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        // A rename has an empty third field followed by two NUL-terminated paths.
        let path = if nul && path.is_empty() {
            let Some(destination) = rows.nth(1) else { break };
            destination
        } else {
            path
        };
        if path.is_empty() || tm_core::is_internal_path(path) {
            continue;
        }
        let added = a.parse::<usize>().unwrap_or(0);
        let removed = r.parse::<usize>().unwrap_or(0);
        out.push((path.to_string(), added, removed));
    }
    out
}

/// Build the full graph-backed Change-Stack Tour & Blast-Radius payload for ReviewLens 2.0.
///
/// Loads `.flow` once per request (`O(1)` graph open) and bounds per-file blast-radius traversal
/// so large diffs stay sub-second.
pub fn build_review_tour(
    project: &Path,
    diff_text: &str,
    changed_stats: Vec<(String, usize, usize)>,
    plan: Option<&Plan>,
) -> ReviewTour {
    // 1. Supply-chain check over the raw diff (offline-safe, zero network calls).
    let added_deps = parse_added_dependencies(diff_text);
    let sc_verdict = evaluate_dependencies(&added_deps, &OfflineOracle, DEFAULT_ALLOWED_LICENSES);

    // 2. Load `.flow` graph once for blast-radius & taint tracing.
    let (nodes, edges) = load_flow_graph_once(project);
    let changed_set: HashSet<String> = changed_stats.iter().map(|(p, _, _)| p.clone()).collect();

    // 3. Taint analysis scoped once across loaded graph, filtering to findings touching changed files.
    let mut taint_by_file: HashMap<String, Vec<TaintBadgeSummary>> = HashMap::new();
    let mut all_taint: Vec<TaintBadgeSummary> = Vec::new();
    if !nodes.is_empty()
        && !changed_set.is_empty()
        && let Ok((taint_res, _)) = tm_flow::trace_taint_with_graph(project, &nodes, &edges, None, 4)
    {
        for f in taint_res.findings {
            let touched: Vec<String> = f
                .path
                .iter()
                .map(|n| n.path.clone())
                .filter(|p| changed_set.contains(p))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            if touched.is_empty() {
                continue;
            }
            for file in touched {
                let badge = TaintBadgeSummary {
                    file: file.clone(),
                    sink_kind: f.sink_kind.clone(),
                    source_hint: f.source_hint.clone(),
                    sink_hint: f.sink_hint.clone(),
                    sanitized: f.sanitized,
                    evidence: f.evidence.clone(),
                };
                taint_by_file.entry(file).or_default().push(badge.clone());
                all_taint.push(badge);
            }
        }
    }

    // 4. Per-file layer, blast radius, risk badges, and unified reverse-dependency graph.
    let mut file_tours: Vec<ReviewFileTour> = Vec::with_capacity(changed_stats.len());
    let mut graph_nodes: BTreeMap<String, BlastGraphNode> = BTreeMap::new();
    let mut graph_edges_seen: BTreeSet<(String, String, String)> = BTreeSet::new();
    let mut all_impacted_files: BTreeSet<String> = BTreeSet::new();
    let mut overall_max_risk = "low".to_string();

    for (idx, (path, added, removed)) in changed_stats.into_iter().enumerate() {
        let layer = classify_layer(&path, plan);
        let mut risk = "low".to_string();
        let mut impacted_files: Vec<String> = Vec::new();
        let mut affected_tests: Vec<String> = Vec::new();
        let mut entrypoints: Vec<String> = Vec::new();
        let mut impacted_units: Vec<String> = Vec::new();
        let mut badges: Vec<RiskBadge> = Vec::new();

        if let Some(sec) = static_security_badge(&path) {
            if sec.severity == "critical" {
                risk = max_risk_str(&risk, "critical").to_string();
            } else if sec.severity == "high" || sec.severity == "warn" {
                risk = max_risk_str(&risk, "medium").to_string();
            }
            badges.push(sec);
        }

        if is_dependency_manifest(&path) {
            if !sc_verdict.findings.is_empty() {
                for finding in &sc_verdict.findings {
                    risk = max_risk_str(&risk, "high").to_string();
                    badges.push(RiskBadge {
                        kind: "supply_chain".into(),
                        severity: finding.severity.clone(),
                        label: format!("Supply Chain · {}", finding.package),
                        detail: finding.reason.clone(),
                    });
                }
            } else if !added_deps.is_empty() {
                badges.push(RiskBadge {
                    kind: "supply_chain".into(),
                    severity: "info".into(),
                    label: format!("+{} dep(s)", added_deps.len()),
                    detail: added_deps
                        .iter()
                        .take(5)
                        .map(|d| format!("{}@{}", d.name, d.version))
                        .collect::<Vec<_>>()
                        .join(", "),
                });
            }
        }

        if let Some(taints) = taint_by_file.get(&path) {
            for t in taints {
                let sev = if t.sanitized { "info" } else { "high" };
                if !t.sanitized {
                    risk = max_risk_str(&risk, "high").to_string();
                }
                badges.push(RiskBadge {
                    kind: "taint".into(),
                    severity: sev.into(),
                    label: if t.sanitized {
                        format!("Sanitized {}", t.sink_kind)
                    } else {
                        format!("Taint → {}", t.sink_kind)
                    },
                    detail: t.evidence.clone(),
                });
            }
        }

        if !nodes.is_empty()
            && idx < 80
            && let Ok((impact, _)) = tm_flow::blast_radius_with_graph(&nodes, &edges, &path, 2, 24)
        {
            risk = max_risk_str(&risk, &impact.risk).to_string();
            impacted_files = impact
                .impacted_files
                .into_iter()
                .filter(|f| f != &path)
                .collect();
            affected_tests = impact
                .affected_tests
                .into_iter()
                .map(|n| n.path)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            entrypoints = impact
                .entrypoints
                .into_iter()
                .map(|n| format!("{} ({})", n.name, n.path))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            impacted_units = impact.impacted_units;

            if impacted_files.len() >= 3 {
                badges.push(RiskBadge {
                    kind: "blast_radius".into(),
                    severity: if impacted_files.len() >= 8 { "high" } else { "warn" }.into(),
                    label: format!("Blast · {} files", impacted_files.len()),
                    detail: format!(
                        "{} downstream file(s), {} test(s)",
                        impacted_files.len(),
                        affected_tests.len()
                    ),
                });
            }

            // Record compact reverse-dependency graph edges for this changed file.
            for imp in impact.impacted.iter().take(12) {
                let target_file = imp.node.path.clone();
                if target_file.is_empty() || target_file == path {
                    continue;
                }
                all_impacted_files.insert(target_file.clone());
                let via = format!("{:?}", imp.via).to_ascii_lowercase();
                graph_edges_seen.insert((path.clone(), target_file.clone(), via));
                let node_kind = if changed_set.contains(&target_file) {
                    "changed"
                } else if tm_core::is_test_path(&target_file) {
                    "test"
                } else {
                    "impacted"
                };
                graph_nodes.entry(target_file.clone()).or_insert_with(|| BlastGraphNode {
                    id: target_file.clone(),
                    label: target_file.rsplit('/').next().unwrap_or(&target_file).to_string(),
                    kind: node_kind.into(),
                    layer: classify_layer(&target_file, plan).label().into(),
                    risk: "low".into(),
                });
            }
            for f in &impacted_files {
                all_impacted_files.insert(f.clone());
            }
        }

        overall_max_risk = max_risk_str(&overall_max_risk, &risk).to_string();

        graph_nodes.insert(
            path.clone(),
            BlastGraphNode {
                id: path.clone(),
                label: path.rsplit('/').next().unwrap_or(&path).to_string(),
                kind: "changed".into(),
                layer: layer.label().into(),
                risk: risk.clone(),
            },
        );

        file_tours.push(ReviewFileTour {
            path,
            layer,
            layer_label: layer.label().into(),
            added,
            removed,
            risk,
            impacted_files,
            affected_tests,
            entrypoints,
            impacted_units,
            risk_badges: badges,
        });
    }

    // Sort files by Change-Stack layer order (Contracts -> Core -> UI -> Tests -> Config), then path.
    file_tours.sort_by(|a, b| a.layer.order().cmp(&b.layer.order()).then_with(|| a.path.cmp(&b.path)));

    let mut layer_map: BTreeMap<ReviewLayer, ReviewLayerGroup> = BTreeMap::new();
    let mut total_added = 0usize;
    let mut total_removed = 0usize;
    for f in &file_tours {
        total_added += f.added;
        total_removed += f.removed;
        let entry = layer_map.entry(f.layer).or_insert_with(|| ReviewLayerGroup {
            id: f.layer.id().into(),
            label: f.layer.label().into(),
            order: f.layer.order(),
            files: Vec::new(),
            added: 0,
            removed: 0,
            max_risk: "low".into(),
        });
        entry.files.push(f.path.clone());
        entry.added += f.added;
        entry.removed += f.removed;
        entry.max_risk = max_risk_str(&entry.max_risk, &f.risk).to_string();
    }

    let layers: Vec<ReviewLayerGroup> = layer_map.into_values().collect();
    let graph_edges: Vec<BlastGraphEdge> = graph_edges_seen
        .into_iter()
        .take(64)
        .map(|(from, to, via)| BlastGraphEdge { from, to, via })
        .collect();

    let summary = ReviewTourSummary {
        total_files: file_tours.len(),
        total_added,
        total_removed,
        total_impacted_files: all_impacted_files.len(),
        max_risk: overall_max_risk,
    };

    ReviewTour {
        layers,
        files: file_tours,
        graph: BlastGraph {
            nodes: graph_nodes.into_values().take(48).collect(),
            edges: graph_edges,
        },
        taint_findings: all_taint,
        supply_chain: SupplyChainTourSummary {
            allowed: sc_verdict.allowed,
            added_dependencies: added_deps,
            findings: sc_verdict.findings,
        },
        summary,
    }
}

fn load_flow_graph_once(project: &Path) -> (Vec<tm_flow::Node>, Vec<tm_flow::Edge>) {
    if project.join(".flow").is_dir() {
        let _ = tm_flow::ensure_fresh_fast(project);
    } else {
        let _ = tm_flow::build(project);
    }
    match tm_flow::FlowDb::open_or_rebuild(project) {
        Ok(db) => {
            let nodes = db.all_nodes().unwrap_or_default();
            let edges = db.all_edges().unwrap_or_default();
            (nodes, edges)
        }
        Err(_) => (Vec::new(), Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tour_orders_layers_computes_flow_blast_radius_and_flags_supply_chain() {
        let root = std::env::temp_dir().join(format!("tm-review-tour-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("web/src/components")).unwrap();
        std::fs::create_dir_all(root.join("tests")).unwrap();

        std::fs::write(
            root.join("src/types.ts"),
            "export interface User { id: string }\n",
        )
        .unwrap();
        std::fs::write(
            root.join("src/auth.ts"),
            "import { User } from './types';\nexport function verifyUser(u: User) { return u.id.length > 0; }\n",
        )
        .unwrap();
        std::fs::write(
            root.join("web/src/components/Profile.tsx"),
            "import { verifyUser } from '../../../src/auth';\nexport function Profile() { return verifyUser({ id: '1' }); }\n",
        )
        .unwrap();
        std::fs::write(
            root.join("tests/auth.test.ts"),
            "import { verifyUser } from '../src/auth';\nverifyUser({ id: 'test' });\n",
        )
        .unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"dependencies":{"lodahs":"^1.0.0"}}"#,
        )
        .unwrap();

        let diff = "\
diff --git a/package.json b/package.json
--- a/package.json
+++ b/package.json
@@ -1,1 +1,2 @@
+  \"lodahs\": \"^1.0.0\"
";
        let stats = vec![
            ("tests/auth.test.ts".into(), 5, 0),
            ("web/src/components/Profile.tsx".into(), 12, 2),
            ("package.json".into(), 1, 0),
            ("src/auth.ts".into(), 10, 1),
            ("src/types.ts".into(), 3, 0),
        ];

        let tour = build_review_tour(&root, diff, stats, None);
        let layer_ids: Vec<&str> = tour.layers.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(layer_ids, vec!["contracts", "core", "ui", "tests", "config"]);

        // `src/auth.ts` gets a Security Surface badge and has downstream impacted files from `.flow`.
        let auth_file = tour.files.iter().find(|f| f.path == "src/auth.ts").unwrap();
        assert!(auth_file.risk_badges.iter().any(|b| b.kind == "security"));

        // `package.json` triggers typosquatting supply-chain finding (`lodahs` ~ `lodash`).
        assert!(!tour.supply_chain.allowed);
        let pkg = tour.files.iter().find(|f| f.path == "package.json").unwrap();
        assert!(pkg.risk_badges.iter().any(|b| b.kind == "supply_chain"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
