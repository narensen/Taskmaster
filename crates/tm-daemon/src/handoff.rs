//! A9: switch a role's provider on a run that is not working, with a handoff.
//!
//! The new provider cannot resume the old one's session, so the next agent gets a compact
//! handoff instead: the plan, the decisions locked in it, what the run changed, what is
//! still failing, and the agents' last words. It is written when the switch is made and
//! read once, by the first agent of the next turn.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tm_core::{Event, Plan, Run, WorkerOutcome};

/// `runs/<id>/handoff.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Handoff {
    #[serde(default)]
    pub id: String,
    /// `"context_handoff"` (provider changed; fresh session with structured packet) or
    /// `"session_resume"` (same provider resumed; model or settings adjusted).
    #[serde(default = "default_handoff_mode")]
    pub mode: String,
    /// Seat → `harness` or `harness · model`, before and after the switch.
    pub from: BTreeMap<String, String>,
    pub to: BTreeMap<String, String>,
    pub text: String,
    pub at: String,
    /// Set ONLY once the incoming provider has acknowledged/consumed the handoff.
    #[serde(default)]
    pub used: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acknowledged_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acknowledged_by: Option<String>,
    /// Structured lossless handoff packet carried across harnesses or forks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub packet: Option<tm_core::HandoffPacket>,
}

fn default_handoff_mode() -> String {
    "context_handoff".into()
}

/// Compile a structured, provider-neutral lossless [`tm_core::HandoffPacket`] alongside text.
pub fn compile_packet(
    facts: &Facts,
    from: &BTreeMap<String, String>,
    to: &BTreeMap<String, String>,
) -> (String, tm_core::HandoffPacket) {
    let text = compile(facts, from, to);
    let decisions = facts
        .plan
        .map(|p| {
            p.contracts
                .iter()
                .take(16)
                .map(|c| format!("contract {}", c.path))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let open_files = facts
        .diff_stat
        .lines()
        .filter_map(|l| l.split('|').next())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains("file changed") && !s.contains("files changed"))
        .take(30)
        .map(str::to_string)
        .collect::<Vec<_>>();
    let open_failures = open_failures(facts.events, facts.run);
    let packet = tm_core::HandoffPacket {
        version: 1,
        from: from.clone(),
        to: to.clone(),
        summary: text.lines().take(6).collect::<Vec<_>>().join("\n"),
        decisions,
        open_files,
        diff_stat: facts.diff_stat.clone(),
        open_failures,
        recent_turns: facts.said.clone(),
        pending_feedback: facts.pending_feedback.clone(),
        original_prompt: facts.original_prompt.map(|s| s.chars().take(2000).collect()),
        worktree: facts.worktree.map(str::to_string),
        multi_repo_context: facts.multi_repo_context.clone(),
        handoff_mode: facts.handoff_mode.to_string(),
        token_estimate: tm_core::estimate_tokens(&text),
        created_at: crate::time::rfc3339_now(),
    };
    (text, packet)
}

pub struct Facts<'a> {
    pub plan: Option<&'a Plan>,
    pub run: &'a Run,
    pub events: &'a [Event],
    pub diff_stat: String,
    pub error: Option<&'a str>,
    /// The agents' last words, newest last.
    pub said: Vec<String>,
    /// Undelivered user feedback (and its typed file/terminal/preview/subagent attachments)
    /// preserved verbatim across provider switches.
    pub pending_feedback: Vec<tm_core::PendingFeedback>,
    /// Original user prompt / constraints preserved across handoffs.
    pub original_prompt: Option<&'a str>,
    /// Active run worktree (or project root) preserved in the handoff packet.
    pub worktree: Option<&'a str>,
    /// Per-repo worktrees, pinned bases, branches, and publish targets when running a multi-repo task.
    pub multi_repo_context: Vec<String>,
    /// `"context_handoff"` vs `"session_resume"`.
    pub handoff_mode: &'a str,
}

/// The handoff text, kept to a few thousand characters.
pub fn compile(facts: &Facts, from: &BTreeMap<String, String>, to: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    let switched: Vec<String> = to
        .iter()
        .map(|(seat, now)| format!("{seat}: {} → {now}", from.get(seat).map(String::as_str).unwrap_or("its default")))
        .collect();
    out.push_str(&format!(
        "Providers were switched on this run ({}) [mode={}]. You start fresh; this is what the earlier agents left.\n",
        switched.join("; "),
        facts.handoff_mode
    ));
    if let Some(prompt) = facts.original_prompt.map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str(&format!(
            "\nOriginal user request & constraints (preserve these):\n{}\n",
            prompt.chars().take(1200).collect::<String>()
        ));
    }
    if let Some(wt) = facts.worktree.map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str(&format!("\nActive worktree: {wt}\n"));
    }
    if !facts.multi_repo_context.is_empty() {
        out.push_str("\nMulti-repo task scope (keep edits and commands strictly inside each repo's worktree):\n");
        for line in &facts.multi_repo_context {
            out.push_str(&format!("- {line}\n"));
        }
    }

    if let Some(plan) = facts.plan {
        out.push_str("\nPlan:\n");
        for page in plan.pages.iter().take(20) {
            let state = facts.run.pages.get(&page.id).map(|s| format!("{:?}", s.state).to_lowercase()).unwrap_or_else(|| "not built".into());
            let route = if page.route.trim().is_empty() { String::new() } else { format!(" {}", page.route.trim()) };
            out.push_str(&format!("- {}{route} owns {} ({state})\n", page.id, page.owned_glob));
        }
        if !plan.contracts.is_empty() {
            out.push_str("\nDecisions locked in the shared contracts (keep them):\n");
            for contract in plan.contracts.iter().take(12) {
                out.push_str(&format!("- {}\n", contract.path));
            }
        }
    }

    let stat = facts.diff_stat.trim();
    if !stat.is_empty() {
        let stat: String = stat.lines().rev().take(25).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
        out.push_str(&format!("\nWhat the run changed:\n{stat}\n"));
    }

    let failures = open_failures(facts.events, facts.run);
    if !failures.is_empty() || facts.error.is_some() {
        out.push_str("\nStill failing:\n");
        if let Some(error) = facts.error.map(str::trim).filter(|e| !e.is_empty()) {
            out.push_str(&format!("- the run: {}\n", error.chars().take(400).collect::<String>()));
        }
        for line in failures {
            out.push_str(&format!("- {line}\n"));
        }
    }

    if !facts.said.is_empty() {
        out.push_str("\nThe earlier agents' last words:\n");
        for words in &facts.said {
            let words: String = words.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
            out.push_str(&format!("- {words}\n"));
        }
    }

    if !facts.pending_feedback.is_empty() {
        out.push_str("\nPending user feedback to address:\n");
        for item in facts.pending_feedback.iter().take(12) {
            let body: String = item.text.trim().chars().take(300).collect();
            out.push_str(&format!("- [to {}] {body}\n", item.to));
            for ctx in item.context.iter().take(8) {
                let formatted = ctx.format_for_prompt();
                for line in formatted.lines().take(6) {
                    out.push_str(&format!("  {line}\n"));
                }
            }
        }
    }
    out.chars().take(8000).collect()
}

/// Pages that have not passed, with the last errors their checks gave.
fn open_failures(events: &[Event], run: &Run) -> Vec<String> {
    let mut last: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for event in events {
        if let Event::WorkerFinished { page, outcome } = event {
            match outcome {
                WorkerOutcome::CheckFailed { errors } => {
                    let lines: Vec<String> = errors.lines().map(str::to_string).collect();
                    last.insert(page.clone(), crate::memory::dedup_diagnostics(&lines, 3));
                }
                WorkerOutcome::Blocked { reason } => {
                    last.insert(page.clone(), vec![reason.clone()]);
                }
                WorkerOutcome::Passed => {
                    last.remove(page);
                }
                _ => {}
            }
        }
    }
    run.pages
        .iter()
        .filter(|(_, state)| state.state != tm_core::PageState::Passed)
        .map(|(page, _)| match last.get(page) {
            Some(errors) if !errors.is_empty() => format!("{page}: {}", errors.join(" | ").chars().take(400).collect::<String>()),
            _ => format!("{page}: not passed"),
        })
        .take(12)
        .collect()
}

/// Use the whole recorded merge range. The final commit alone can be a graph refresh.
pub fn diff_stat(project: &Path, status: &Value, base: Option<&str>, branch: Option<&str>) -> String {
    let range = if let (Some(from), Some(head)) = (status["merged_from"].as_str(), status["merged_head"].as_str()) {
        format!("{from}..{head}")
    } else if let Some(merge) = status["merge_commit"].as_str() {
        format!("{merge}^1..{merge}")
    } else if let (Some(base), Some(branch)) = (base, branch) {
        format!("{base}..{branch}")
    } else {
        return String::new();
    };
    crate::git::project_diff(project, &["--stat", "--stat-width=100", &range], &[]).unwrap_or_default()
}

/// Peek at the unconsumed handoff text WITHOUT marking it used yet.
/// Call [`acknowledge_pending`] once the incoming provider has actually accepted/completed the turn.
pub fn peek_pending_text(records: &crate::store::Records, run: &str) -> Option<String> {
    records.handoff(run).ok().flatten().filter(|h| !h.used).map(|h| h.text)
}

/// Mark a pending handoff consumed ONLY after the incoming provider acknowledges it.
/// Safe to call repeatedly (idempotent).
pub fn acknowledge_pending(records: &crate::store::Records, run: &str, actor: &str) -> bool {
    let Ok(Some(mut handoff)) = records.handoff(run) else {
        return false;
    };
    if handoff.used {
        return false;
    }
    handoff.used = true;
    handoff.acknowledged_at = Some(crate::time::rfc3339_now());
    handoff.acknowledged_by = Some(actor.to_string());
    records.save_handoff(run, &handoff).is_ok()
}

/// Peek at any handoff (used or pending) without consuming it.
pub fn peek(records: &crate::store::Records, run: &str) -> Option<Handoff> {
    records.handoff(run).ok().flatten()
}

/// The handoff for a brief: the text once, then never again.
pub fn brief_section(text: &str) -> String {
    format!("\n\nHandoff from the earlier provider:\n{}\n", text.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handoff_names_the_switch_the_plan_the_failures_and_the_last_words() {
        let run = Run::replay_with(1, false, vec![]);
        let from = BTreeMap::from([("worker".to_string(), "claude".to_string())]);
        let to = BTreeMap::from([("worker".to_string(), "codex · gpt-5".to_string())]);
        let facts = Facts {
            plan: None,
            run: &run,
            events: &[],
            diff_stat: " app/a/page.tsx | 12 ++++++\n 1 file changed, 12 insertions(+)\n".into(),
            error: Some("the build failed: Cannot find module './theme'"),
            said: vec!["I could not find the theme file.".into()],
            original_prompt: Some("Build landing page strictly in monochrome dark mode."),
            worktree: Some("/tmp/wt"),
            multi_repo_context: Vec::new(),
            handoff_mode: "context_handoff",
            pending_feedback: vec![tm_core::PendingFeedback {
                id: "n1".into(),
                to: "page:home".into(),
                text: "Fix header spacing and test failure".into(),
                queued: true,
                context: vec![
                    tm_core::FeedbackContext::Diff {
                        path: "app/a/page.tsx".into(),
                        repo_id: None,
                        repo_name: None,
                        revision: Some("abc12345".into()),
                        side: Some("new".into()),
                        start_line: Some(10),
                        end_line: Some(14),
                        excerpt: Some("+const gap = 4;".into()),
                        note: None,
                        owner: Some("page:home".into()),
                    },
                    tm_core::FeedbackContext::Terminal {
                        terminal_id: Some("term-1".into()),
                        run_id: Some("r1".into()),
                        worker_id: None,
                        repo_id: None,
                        repo_name: None,
                        cwd: Some("/tmp/wt".into()),
                        excerpt: "Error: assertion failed".into(),
                        note: None,
                        redacted: false,
                    },
                    tm_core::FeedbackContext::Preview {
                        route: "/home".into(),
                        viewport: Some("390x844".into()),
                        selector: Some("header.hero".into()),
                        note: Some("Overlaps on phone".into()),
                        owner: Some("page:home".into()),
                        source_file: Some("app/a/page.tsx".into()),
                        screenshot_data_url: None,
                    },
                ],
            }],
        };
        let (text, packet) = compile_packet(&facts, &from, &to);
        assert!(text.contains("worker: claude → codex · gpt-5"), "{text}");
        assert!(text.contains("1 file changed"));
        assert!(text.contains("Cannot find module './theme'"));
        assert!(text.contains("I could not find the theme file."));
        assert!(text.contains("Pending user feedback"), "{text}");
        assert!(text.contains("app/a/page.tsx:10-14"), "{text}");
        assert!(text.contains("Error: assertion failed"), "{text}");
        assert!(text.contains("selector=header.hero"), "{text}");
        assert_eq!(packet.pending_feedback.len(), 1);
        assert_eq!(packet.pending_feedback[0].context.len(), 3);
        assert!(brief_section(&text).starts_with("\n\nHandoff from the earlier provider:\n"));
    }
}
