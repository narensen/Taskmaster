//! Durable custom workflows engine: stores multi-step workflows (run, shell, notify)
//! under `.taskmaster/workflows.json` with HMAC-SHA256 webhook triggers and persisted run logs.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use ring::hmac;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::secret::random_hex;
use crate::secrets::SecretVault;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkflowStep {
    pub id: String,
    pub name: String,
    /// `run` | `shell` | `notify`
    pub kind: String,
    pub command_or_prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    #[serde(default)]
    pub auto_approve: bool,
}

impl Default for WorkflowStep {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            kind: "run".into(),
            command_or_prompt: String::new(),
            condition: None,
            auto_approve: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkflowDef {
    pub id: String,
    pub name: String,
    /// `manual` | `webhook` | `run_done` | `pr_opened`
    pub trigger: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub webhook_secret_hint: String,
    #[serde(default)]
    pub steps: Vec<WorkflowStep>,
    #[serde(default)]
    pub run_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_status: Option<String>,
}

impl Default for WorkflowDef {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            trigger: "manual".into(),
            enabled: true,
            webhook_secret_hint: String::new(),
            steps: Vec::new(),
            run_count: 0,
            last_run_at: None,
            last_status: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowExecutionLog {
    pub id: String,
    pub workflow_id: String,
    pub trigger: String,
    pub ok: bool,
    pub started_at: String,
    pub finished_at: String,
    pub step_outputs: Vec<Value>,
}

fn workflows_path(project: &Path) -> PathBuf {
    project.join(".taskmaster/workflows.json")
}

fn workflow_runs_path(project: &Path) -> PathBuf {
    project.join(".taskmaster/workflow-runs.json")
}

pub fn list_workflows(project: &Path) -> Vec<WorkflowDef> {
    std::fs::read_to_string(workflows_path(project))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_workflows(project: &Path, items: &[WorkflowDef]) -> anyhow::Result<()> {
    let path = workflows_path(project);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(items)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn list_workflow_logs(project: &Path) -> Vec<WorkflowExecutionLog> {
    std::fs::read_to_string(workflow_runs_path(project))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn record_workflow_log(project: &Path, entry: WorkflowExecutionLog) -> anyhow::Result<()> {
    let mut logs = list_workflow_logs(project);
    logs.insert(0, entry);
    logs.truncate(100);
    let path = workflow_runs_path(project);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&logs)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn upsert_workflow(
    project: &Path,
    mut def: WorkflowDef,
    webhook_secret: Option<&str>,
) -> anyhow::Result<WorkflowDef> {
    if def.name.trim().is_empty() {
        anyhow::bail!("workflow `name` is required");
    }
    if def.id.trim().is_empty() {
        def.id = format!("wf-{}", random_hex(4)?);
    } else {
        def.id = def
            .id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .take(48)
            .collect();
    }
    if let Some(sec) = webhook_secret.map(str::trim).filter(|s| !s.is_empty()) {
        crate::web_access::default_vault().set("taskmaster-wf-webhook", &def.id, sec)?;
        def.webhook_secret_hint = "configured".into();
    }
    let mut list = list_workflows(project);
    if let Some(existing) = list.iter_mut().find(|w| w.id == def.id) {
        if def.webhook_secret_hint.is_empty() {
            def.webhook_secret_hint = existing.webhook_secret_hint.clone();
        }
        def.run_count = existing.run_count;
        def.last_run_at = existing.last_run_at.clone();
        def.last_status = existing.last_status.clone();
        *existing = def.clone();
    } else {
        list.push(def.clone());
    }
    save_workflows(project, &list)?;
    Ok(def)
}

pub fn delete_workflow(project: &Path, id: &str) -> anyhow::Result<bool> {
    let mut list = list_workflows(project);
    let before = list.len();
    list.retain(|w| w.id != id);
    if list.len() == before {
        return Ok(false);
    }
    let _ = crate::web_access::default_vault().delete("taskmaster-wf-webhook", id);
    save_workflows(project, &list)?;
    Ok(true)
}

/// Verify GitHub-style `sha256=<hex>` HMAC-SHA256 signature against `body`.
pub fn verify_webhook_hmac(secret: &str, body: &[u8], header_sig: &str) -> bool {
    let hex_part = header_sig.trim().strip_prefix("sha256=").unwrap_or(header_sig.trim());
    let Ok(sig_bytes) = decode_hex(hex_part) else {
        return false;
    };
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    hmac::verify(&key, body, &sig_bytes).is_ok()
}

pub fn sign_webhook_hmac(secret: &str, body: &[u8]) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    let tag = hmac::sign(&key, body);
    let mut hex = String::with_capacity(tag.as_ref().len() * 2 + 7);
    hex.push_str("sha256=");
    for b in tag.as_ref() {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

fn decode_hex(raw: &str) -> Result<Vec<u8>, ()> {
    if !raw.len().is_multiple_of(2) || raw.is_empty() {
        return Err(());
    }
    let mut out = Vec::with_capacity(raw.len() / 2);
    for i in (0..raw.len()).step_by(2) {
        let byte = u8::from_str_radix(&raw[i..i + 2], 16).map_err(|_| ())?;
        out.push(byte);
    }
    Ok(out)
}

pub fn condition_matches(condition: Option<&str>, prev_ok: bool, payload: &Value) -> bool {
    let Some(cond) = condition.map(str::trim).filter(|s| !s.is_empty()) else {
        return prev_ok;
    };
    match cond {
        "always" => true,
        "on_failure" => !prev_ok,
        "on_success" => prev_ok,
        other => payload.to_string().contains(other),
    }
}

pub async fn run_shell_step(project: &Path, command: &str) -> Value {
    let mut cmd = if cfg!(windows) {
        let mut c = tokio::process::Command::new("cmd");
        c.args(["/C", command]);
        c
    } else {
        let mut c = tokio::process::Command::new("sh");
        c.args(["-c", command]);
        c
    };
    cmd.current_dir(project)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match tokio::time::timeout(Duration::from_secs(60), cmd.output()).await {
        Ok(Ok(out)) => {
            let stdout = crate::secrets::redact_text(&String::from_utf8_lossy(&out.stdout));
            let stderr = crate::secrets::redact_text(&String::from_utf8_lossy(&out.stderr));
            json!({
                "ok": out.status.success(),
                "exit_code": out.status.code(),
                "stdout": stdout.chars().take(4000).collect::<String>(),
                "stderr": stderr.chars().take(4000).collect::<String>(),
            })
        }
        Ok(Err(e)) => json!({ "ok": false, "error": e.to_string() }),
        Err(_) => json!({ "ok": false, "error": "shell step timed out after 60s" }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflow_crud_and_hmac_webhook_verification_work() {
        let dir = std::env::temp_dir().join(format!("tm-wf-test-{}", random_hex(4).unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let wf = WorkflowDef {
            id: String::new(),
            name: "PR Audit Workflow".into(),
            trigger: "webhook".into(),
            enabled: true,
            webhook_secret_hint: String::new(),
            steps: vec![WorkflowStep {
                id: "s1".into(),
                name: "Run cargo test".into(),
                kind: "shell".into(),
                command_or_prompt: "echo ok".into(),
                condition: Some("always".into()),
                auto_approve: false,
            }],
            ..Default::default()
        };
        let saved = upsert_workflow(&dir, wf, None).unwrap();
        assert!(saved.id.starts_with("wf-"));
        assert_eq!(list_workflows(&dir).len(), 1);

        let payload = br#"{"action":"opened"}"#;
        let sig = sign_webhook_hmac("topsecret", payload);
        assert!(verify_webhook_hmac("topsecret", payload, &sig));
        assert!(!verify_webhook_hmac("wrong", payload, &sig));

        assert!(condition_matches(Some("always"), false, &json!({})));
        assert!(condition_matches(Some("on_failure"), false, &json!({})));
        assert!(!condition_matches(Some("on_success"), false, &json!({})));

        assert!(delete_workflow(&dir, &saved.id).unwrap());
        assert!(list_workflows(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
