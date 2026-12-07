//! SARIF 2.1.0 serialization for headless CI & GitHub Code Scanning (`tm-review --sarif`).

use serde_json::{Value, json};

use crate::findings::Kind;
use crate::history::Outcome;
use crate::run::Report;

pub const SARIF_SCHEMA: &str = "https://json.schemastore.org/sarif-2.1.0.json";

pub fn rule_id(kind: Kind) -> &'static str {
    match kind {
        Kind::Security => "TM-SEC",
        Kind::Bug => "TM-BUG",
        Kind::Rule => "TM-RULE",
        Kind::Lint => "TM-LINT",
    }
}

pub fn sarif_level(kind: Kind) -> &'static str {
    match kind {
        Kind::Security | Kind::Bug => "error",
        Kind::Rule | Kind::Lint => "warning",
    }
}

fn rule_descriptors() -> Value {
    json!([
        {
            "id": "TM-SEC",
            "name": "TaskmasterSecurityFinding",
            "shortDescription": { "text": "Verified security issue found by tm-review" },
            "defaultConfiguration": { "level": "error" },
            "properties": { "tags": ["security", "taskmaster"] }
        },
        {
            "id": "TM-BUG",
            "name": "TaskmasterBugFinding",
            "shortDescription": { "text": "Verified correctness bug found by tm-review" },
            "defaultConfiguration": { "level": "error" },
            "properties": { "tags": ["correctness", "taskmaster"] }
        },
        {
            "id": "TM-RULE",
            "name": "TaskmasterReviewRuleViolation",
            "shortDescription": { "text": "Project REVIEW.md rule violation confirmed by verifier" },
            "defaultConfiguration": { "level": "warning" },
            "properties": { "tags": ["maintainability", "taskmaster"] }
        },
        {
            "id": "TM-LINT",
            "name": "TaskmasterLintFinding",
            "shortDescription": { "text": "Static analyzer or linter finding" },
            "defaultConfiguration": { "level": "warning" },
            "properties": { "tags": ["lint", "taskmaster"] }
        }
    ])
}

/// Convert a [`Report`] into a standards-compliant SARIF 2.1.0 JSON object.
/// Only confirmed findings are emitted as SARIF results so Code Scanning stays noise-free.
pub fn to_sarif(report: &Report) -> Value {
    let results: Vec<Value> = report
        .findings
        .iter()
        .filter(|j| j.outcome == Outcome::Confirmed)
        .map(|j| {
            let rid = rule_id(j.finding.kind);
            let uri = j.finding.file.replace('\\', "/");
            let line = j.finding.line.max(1);
            let fingerprint = format!("{rid}:{uri}:{line}");
            json!({
                "ruleId": rid,
                "level": sarif_level(j.finding.kind),
                "message": {
                    "text": j.finding.failure,
                },
                "locations": [
                    {
                        "physicalLocation": {
                            "artifactLocation": { "uri": uri },
                            "region": { "startLine": line }
                        }
                    }
                ],
                "partialFingerprints": {
                    "primaryLocationLineHash": fingerprint
                },
                "properties": {
                    "reviewer": report.reviewer,
                    "verifier": report.verifier,
                    "why": j.why,
                }
            })
        })
        .collect();

    json!({
        "$schema": SARIF_SCHEMA,
        "version": "2.1.0",
        "runs": [
            {
                "tool": {
                    "driver": {
                        "name": "tm-review",
                        "version": env!("CARGO_PKG_VERSION"),
                        "informationUri": "https://github.com/narensen/Taskmaster",
                        "rules": rule_descriptors(),
                    }
                },
                "versionControlProvenance": [
                    {
                        "revisionId": report.head,
                        "mappedTo": { "uriBaseId": "%SRCROOT%" }
                    }
                ],
                "results": results,
                "properties": {
                    "base": report.base,
                    "head": report.head,
                    "reviewer": report.reviewer,
                    "verifier": report.verifier,
                    "reviewed": report.reviewed,
                    "dropped": report.dropped,
                    "duplicates": report.duplicates,
                }
            }
        ]
    })
}

pub fn render_sarif(report: &Report) -> String {
    serde_json::to_string_pretty(&to_sarif(report)).unwrap_or_else(|_| "{}".into()) + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::findings::Finding;
    use crate::history::Judged;
    use tm_harness::Usage;

    #[test]
    fn sarif_output_matches_2_1_0_and_includes_only_confirmed_findings() {
        let report = Report {
            at: "2026-12-07T00:00:00Z".into(),
            base: "aaaaaaaaaa".into(),
            head: "bbbbbbbbbb".into(),
            dirty: false,
            reviewer: "claude".into(),
            verifier: "codex".into(),
            reviewed: true,
            findings: vec![
                Judged {
                    finding: Finding {
                        kind: Kind::Security,
                        file: "src/auth.rs".into(),
                        line: 42,
                        failure: "Missing token expiration check".into(),
                    },
                    outcome: Outcome::Confirmed,
                    why: Some("verified in auth.rs".into()),
                },
                Judged {
                    finding: Finding {
                        kind: Kind::Bug,
                        file: "src/app.rs".into(),
                        line: 10,
                        failure: "False positive".into(),
                    },
                    outcome: Outcome::Rejected,
                    why: Some("handled by caller".into()),
                },
            ],
            dropped: 0,
            duplicates: 1,
            failed: Vec::new(),
            lint_notes: Vec::new(),
            has_rules: true,
            usage: Usage::default(),
        };

        let sarif = to_sarif(&report);
        assert_eq!(sarif["version"], "2.1.0");
        assert_eq!(sarif["$schema"], SARIF_SCHEMA);
        let results = sarif["runs"][0]["results"].as_array().unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["ruleId"], "TM-SEC");
        assert_eq!(results[0]["level"], "error");
        assert_eq!(results[0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"], "src/auth.rs");
        assert_eq!(results[0]["locations"][0]["physicalLocation"]["region"]["startLine"], 42);
    }
}
