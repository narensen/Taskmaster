//! Branching session tree, lossless cross-harness handoff packets, and smart compaction types.
//!
//! Pure domain types and algorithms — zero I/O lives in `tm-core`.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

/// One node in a branching run/session lineage tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionNode {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub root_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_turn: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_checkpoint: Option<String>,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub compactions: usize,
    #[serde(default)]
    pub has_handoff: bool,
}

/// Complete lineage tree rooted at `root_id` focused on `focus_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTree {
    pub root_id: String,
    pub focus_id: String,
    pub nodes: Vec<SessionNode>,
    /// Ordered path from `root_id` down to `focus_id` (inclusive).
    pub ancestors: Vec<String>,
    /// Parent run id -> ordered child run ids.
    pub children: BTreeMap<String, Vec<String>>,
}

impl SessionTree {
    /// Build a branching session tree around `focus_id` from a flat list of nodes.
    pub fn build(mut nodes: Vec<SessionNode>, focus_id: &str) -> Self {
        let by_id: HashMap<String, SessionNode> =
            nodes.iter().cloned().map(|n| (n.id.clone(), n)).collect();

        // Walk upward from focus_id to find true root (cycle-safe).
        let mut chain = Vec::new();
        let mut seen = HashSet::new();
        let mut cur = focus_id.to_string();
        while seen.insert(cur.clone()) {
            chain.push(cur.clone());
            match by_id.get(&cur).and_then(|n| n.parent_id.as_ref()) {
                Some(parent) if by_id.contains_key(parent) => cur = parent.clone(),
                _ => break,
            }
        }
        chain.reverse();
        let root_id = chain
            .first()
            .cloned()
            .or_else(|| by_id.get(focus_id).map(|n| n.root_id.clone()))
            .unwrap_or_else(|| focus_id.to_string());

        // Filter nodes belonging to this root family.
        nodes.retain(|n| n.id == root_id || n.root_id == root_id || chain.contains(&n.id));
        nodes.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));

        let mut children: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for node in &nodes {
            if let Some(parent) = &node.parent_id {
                children.entry(parent.clone()).or_default().push(node.id.clone());
            }
        }

        Self {
            root_id,
            focus_id: focus_id.to_string(),
            nodes,
            ancestors: chain,
            children,
        }
    }
}

/// Lossless, provider-neutral handoff packet compiled when switching harnesses or forking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffPacket {
    #[serde(default = "default_packet_version")]
    pub version: u32,
    pub from: BTreeMap<String, String>,
    pub to: BTreeMap<String, String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub decisions: Vec<String>,
    #[serde(default)]
    pub open_files: Vec<String>,
    #[serde(default)]
    pub diff_stat: String,
    #[serde(default)]
    pub open_failures: Vec<String>,
    #[serde(default)]
    pub recent_turns: Vec<String>,
    #[serde(default)]
    pub token_estimate: usize,
    pub created_at: String,
}

fn default_packet_version() -> u32 {
    1
}

/// Record of one smart context compaction pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionSnapshot {
    pub id: String,
    pub turn_index: usize,
    pub tokens_before: usize,
    pub tokens_after: usize,
    pub saved_tokens: usize,
    pub summary: String,
    #[serde(default)]
    pub preserved_facts: Vec<String>,
    pub dropped_entries: usize,
    pub created_at: String,
}

/// Compact older transcript lines while preserving concrete decisions, file paths, errors,
/// and the `keep_recent` most recent entries verbatim.
pub fn compact_transcript_entries(
    entries: &[String],
    keep_recent: usize,
    max_summary_chars: usize,
) -> (String, Vec<String>, usize) {
    if entries.len() <= keep_recent {
        return (String::new(), Vec::new(), 0);
    }
    let split = entries.len() - keep_recent;
    let older = &entries[..split];
    let mut facts = Vec::new();
    let mut seen = HashSet::new();

    for line in older {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let high_signal = lower.contains("error")
            || lower.contains("failed")
            || lower.contains("fixed")
            || lower.contains("decid")
            || lower.contains("contract")
            || lower.contains("schema")
            || lower.contains("api")
            || lower.contains("test")
            || lower.contains(".rs")
            || lower.contains(".ts")
            || lower.contains(".tsx");
        if high_signal {
            let compact: String = trimmed
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(180)
                .collect();
            if seen.insert(compact.clone()) && facts.len() < 16 {
                facts.push(compact);
            }
        }
    }

    if facts.is_empty() {
        for line in older.iter().take(6) {
            let compact: String = line
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(160)
                .collect();
            if !compact.is_empty() && seen.insert(compact.clone()) {
                facts.push(compact);
            }
        }
    }

    let mut summary = format!(
        "Compacted {} earlier transcript entries into {} preserved facts:\n",
        split,
        facts.len()
    );
    for fact in &facts {
        let next = format!("- {fact}\n");
        if summary.len() + next.len() > max_summary_chars {
            break;
        }
        summary.push_str(&next);
    }
    (summary, facts, split)
}

/// Rough token estimator (~4 chars per token).
pub fn estimate_tokens(text: &str) -> usize {
    text.len().div_ceil(4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_tree_computes_root_ancestors_and_children() {
        let nodes = vec![
            SessionNode {
                id: "run-root".into(),
                parent_id: None,
                root_id: "run-root".into(),
                fork_turn: None,
                fork_checkpoint: None,
                label: "Root".into(),
                harness: "claude".into(),
                model: None,
                phase: "done".into(),
                created_at: "2026-12-07T00:00:00Z".into(),
                compactions: 1,
                has_handoff: false,
            },
            SessionNode {
                id: "run-a".into(),
                parent_id: Some("run-root".into()),
                root_id: "run-root".into(),
                fork_turn: Some(2),
                fork_checkpoint: Some("abc123".into()),
                label: "Branch A".into(),
                harness: "codex".into(),
                model: Some("gpt-5".into()),
                phase: "building".into(),
                created_at: "2026-12-07T00:05:00Z".into(),
                compactions: 0,
                has_handoff: true,
            },
            SessionNode {
                id: "run-a1".into(),
                parent_id: Some("run-a".into()),
                root_id: "run-root".into(),
                fork_turn: Some(4),
                fork_checkpoint: Some("def456".into()),
                label: "Leaf A1".into(),
                harness: "grok".into(),
                model: None,
                phase: "done".into(),
                created_at: "2026-12-07T00:10:00Z".into(),
                compactions: 0,
                has_handoff: false,
            },
        ];
        let tree = SessionTree::build(nodes, "run-a1");
        assert_eq!(tree.root_id, "run-root");
        assert_eq!(tree.ancestors, vec!["run-root", "run-a", "run-a1"]);
        assert_eq!(tree.children.get("run-root"), Some(&vec!["run-a".to_string()]));
        assert_eq!(tree.children.get("run-a"), Some(&vec!["run-a1".to_string()]));
    }

    #[test]
    fn compact_transcript_keeps_high_signal_facts() {
        let entries = vec![
            "Started exploring repository".into(),
            "Decided to lock API schema in src/api.rs".into(),
            "Test failed with error in crates/tm-core/src/run.rs".into(),
            "Fixed compilation error in run.rs".into(),
            "Final verification passed".into(),
            "Ready for review".into(),
        ];
        let (summary, facts, dropped) = compact_transcript_entries(&entries, 2, 2000);
        assert_eq!(dropped, 4);
        assert!(facts.len() >= 2);
        assert!(summary.contains("src/api.rs"));
    }
}
