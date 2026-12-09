//! Discover and import local external coding CLI session transcripts (`~/.claude/projects` and `~/.codex/sessions`)
//! into searchable read-only Taskmaster runs.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};
use tm_core::Event;

use crate::store::Records;
use crate::time::rfc3339_now;

#[derive(Debug, Clone, Serialize)]
pub struct ExternalSessionSummary {
    pub source: String,
    pub id: String,
    pub title: String,
    pub project: Option<String>,
    pub path: String,
    pub message_count: usize,
    pub updated_at: Option<String>,
    pub preview: String,
}

#[derive(Debug, Clone)]
pub struct ParsedMessage {
    pub role: String,
    pub text: String,
}

fn collect_jsonl_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 4 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_jsonl_files(&p, depth + 1, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            out.push(p);
        }
    }
}

fn extract_text_field(val: &Value) -> String {
    if let Some(s) = val.as_str() {
        return s.to_string();
    }
    if let Some(arr) = val.as_array() {
        let mut parts = Vec::new();
        for item in arr {
            if let Some(t) = item.get("text").and_then(Value::as_str) {
                parts.push(t);
            } else if let Some(c) = item.get("content").and_then(Value::as_str) {
                parts.push(c);
            }
        }
        return parts.join("\n");
    }
    String::new()
}

pub fn parse_transcript_jsonl(source: &str, raw: &str) -> Vec<ParsedMessage> {
    let mut msgs = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if source == "claude" {
            let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
            if matches!(kind, "user" | "assistant") {
                let text = v
                    .pointer("/message/content")
                    .map(extract_text_field)
                    .unwrap_or_default();
                let clean = text.trim();
                if !clean.is_empty() {
                    msgs.push(ParsedMessage {
                        role: kind.to_string(),
                        text: clean.to_string(),
                    });
                }
            }
        } else {
            // Codex CLI rollout jsonl (`payload.role` / `payload.content` or `role`/`content` or `type == "message"`).
            let role = v
                .pointer("/payload/role")
                .or_else(|| v.get("role"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if matches!(role, "user" | "assistant") {
                let text = v
                    .pointer("/payload/content")
                    .or_else(|| v.get("content"))
                    .map(extract_text_field)
                    .unwrap_or_default();
                let clean = text.trim();
                if !clean.is_empty() {
                    msgs.push(ParsedMessage {
                        role: role.to_string(),
                        text: clean.to_string(),
                    });
                }
            }
        }
    }
    msgs
}

pub fn discover_external_sessions(limit: usize) -> Vec<ExternalSessionSummary> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let mut results = Vec::new();

    for (source, root) in [
        ("claude", home.join(".claude").join("projects")),
        ("codex", home.join(".codex").join("sessions")),
    ] {
        let mut files = Vec::new();
        collect_jsonl_files(&root, 0, &mut files);
        for path in files.into_iter().take(60) {
            let Ok(raw) = std::fs::read_to_string(&path) else {
                continue;
            };
            let msgs = parse_transcript_jsonl(source, &raw);
            if msgs.is_empty() {
                continue;
            }
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("session")
                .to_string();
            let first_user = msgs
                .iter()
                .find(|m| m.role == "user")
                .map(|m| m.text.lines().next().unwrap_or("").trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| stem.clone());
            let project = path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .map(str::to_string);
            let preview = msgs
                .last()
                .map(|m| m.text.chars().take(160).collect())
                .unwrap_or_default();
            results.push(ExternalSessionSummary {
                source: source.to_string(),
                id: stem,
                title: first_user.chars().take(80).collect(),
                project,
                path: path.display().to_string(),
                message_count: msgs.len(),
                updated_at: None,
                preview,
            });
        }
    }

    results.truncate(limit.clamp(1, 100));
    results
}

pub fn import_session_by_path(
    project: &Path,
    records: &Records,
    source: &str,
    session_id: &str,
    transcript_path: Option<&Path>,
) -> anyhow::Result<String> {
    let found_path = if let Some(p) = transcript_path {
        p.to_path_buf()
    } else {
        let list = discover_external_sessions(100);
        let hit = list
            .into_iter()
            .find(|s| s.id == session_id && (source.is_empty() || s.source == source))
            .ok_or_else(|| anyhow::anyhow!("external session `{session_id}` not found"))?;
        PathBuf::from(hit.path)
    };
    let raw = std::fs::read_to_string(&found_path)?;
    let msgs = parse_transcript_jsonl(source, &raw);
    if msgs.is_empty() {
        anyhow::bail!("no user/assistant messages found in `{}`", found_path.display());
    }
    let prompt = msgs
        .iter()
        .find(|m| m.role == "user")
        .map(|m| m.text.clone())
        .unwrap_or_else(|| format!("Imported {source} session {session_id}"));
    let run_id = format!(
        "run-imp-{}",
        crate::secret::random_hex(4).unwrap_or_else(|_| "0001".into())
    );
    let now = rfc3339_now();
    records.save_request(
        &run_id,
        &crate::RunRequest {
            prompt: Some(prompt.clone()),
            mode: crate::RunMode::Agent,
            ..Default::default()
        },
    )?;
    records.save_events(
        &run_id,
        &[
            Event::AgentTurn {
                plan: tm_core::Plan {
                    pages: vec![tm_core::PagePlan {
                        id: "imported".into(),
                        brief: prompt.clone(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            },
            Event::VerifyFinished {
                failing: Default::default(),
                ok: true,
            },
        ],
    )?;
    records.save_status(
        &run_id,
        &json!({
            "phase": "done",
            "imported_from": source,
            "source_id": session_id,
            "finished_at": now,
        }),
    )?;

    let run_dir = crate::run_directory(project, &run_id);
    std::fs::create_dir_all(&run_dir)?;
    let mut lines = Vec::new();
    for m in &msgs {
        lines.push(
            json!({
                "kind": if m.role == "user" { "turn" } else { "text" },
                "agent": if m.role == "user" { "you" } else { "master" },
                "text": m.text,
                "at": now,
            })
            .to_string(),
        );
    }
    std::fs::write(run_dir.join("agents.jsonl"), lines.join("\n") + "\n")?;
    Ok(run_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_and_codex_jsonl_transcripts_and_imports_run() {
        let claude_jsonl = r#"
{"type":"user","message":{"role":"user","content":"Fix login timeout bug"}}
{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Increased connect timeout to 15s and added unit tests."}]}}
"#;
        let msgs = parse_transcript_jsonl("claude", claude_jsonl);
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].role, "user");
        assert!(msgs[1].text.contains("15s"));

        let codex_jsonl = r#"
{"payload":{"role":"user","content":"Refactor retry backoff"}}
{"payload":{"role":"assistant","content":[{"text":"Done with exponential jitter."}]}}
"#;
        let cmsgs = parse_transcript_jsonl("codex", codex_jsonl);
        assert_eq!(cmsgs.len(), 2);

        let dir = std::env::temp_dir().join(format!("tm-hist-imp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src_file = dir.join("sess-1.jsonl");
        std::fs::write(&src_file, claude_jsonl).unwrap();

        let records = Records::new(std::sync::Arc::new(crate::store::FileStore::new(&dir)));
        let run_id = import_session_by_path(&dir, &records, "claude", "sess-1", Some(&src_file)).unwrap();
        assert!(run_id.starts_with("run-imp-"));
        assert!(crate::run_directory(&dir, &run_id).join("agents.jsonl").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
