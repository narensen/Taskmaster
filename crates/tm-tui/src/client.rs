//! HTTP + SSE client connecting `tm-tui` to a running `tm-daemon`.

use std::io::{BufRead, BufReader};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub struct DaemonClient {
    pub base_url: String,
    pub token: Option<String>,
    pub project: Option<String>,
}

#[derive(Debug, Clone)]
pub enum SseMessage {
    Event { id: Option<String>, data: Value },
    Agent(Value),
    Idle(String),
    Error(String),
}

pub struct SseHandle {
    stop: Arc<AtomicBool>,
}

impl SseHandle {
    pub fn close(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for SseHandle {
    fn drop(&mut self) {
        self.close();
    }
}

impl DaemonClient {
    pub fn new(base_url: String, token: Option<String>, project: Option<String>) -> Self {
        let base_url = base_url.trim().trim_end_matches('/').to_string();
        Self { base_url, token, project }
    }

    /// Resolve URL & token from CLI args, environment (`TASKMASTER_URL`, `TASKMASTER_TOKEN`),
    /// or `~/.taskmaster/daemon.json` if present.
    pub fn discover(url: Option<String>, token: Option<String>, project: Option<String>) -> Self {
        let mut resolved_url = url
            .or_else(|| std::env::var("TASKMASTER_URL").ok())
            .filter(|s| !s.trim().is_empty());
        let mut resolved_token = token
            .or_else(|| std::env::var("TASKMASTER_TOKEN").ok())
            .filter(|s| !s.trim().is_empty());

        if (resolved_url.is_none() || resolved_token.is_none())
            && let Some(home) = std::env::var_os("HOME")
        {
            let info_path = std::path::PathBuf::from(home).join(".taskmaster/daemon.json");
            if let Ok(raw) = std::fs::read_to_string(info_path)
                && let Ok(v) = serde_json::from_str::<Value>(&raw)
            {
                if resolved_url.is_none() {
                    resolved_url = v["url"].as_str().map(str::to_string);
                }
                if resolved_token.is_none() {
                    resolved_token = v["token"].as_str().map(str::to_string);
                }
            }
        }

        Self::new(
            resolved_url.unwrap_or_else(|| "http://127.0.0.1:8737".into()),
            resolved_token,
            project,
        )
    }

    fn agent(&self) -> ureq::Agent {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(3))
            .timeout_read(Duration::from_secs(10))
            .build()
    }

    fn apply_headers(&self, mut req: ureq::Request) -> ureq::Request {
        if let Some(ref tok) = self.token {
            req = req.set("Authorization", &format!("Bearer {tok}"));
        }
        if let Some(ref proj) = self.project {
            req = req.set("X-Taskmaster-Project", proj);
        }
        req
    }

    pub fn get_json(&self, path: &str) -> Result<Value> {
        let url = format!("{}{}", self.base_url, path);
        let req = self.apply_headers(self.agent().get(&url));
        match req.call() {
            Ok(resp) => resp.into_json::<Value>().context("invalid JSON response"),
            Err(ureq::Error::Status(code, resp)) => {
                let body = resp.into_string().unwrap_or_default();
                bail!("HTTP {code}: {body}");
            }
            Err(err) => bail!("request failed: {err}"),
        }
    }

    pub fn post_json(&self, path: &str, body: Value) -> Result<Value> {
        let url = format!("{}{}", self.base_url, path);
        let req = self.apply_headers(self.agent().post(&url).set("Content-Type", "application/json"));
        match req.send_json(body) {
            Ok(resp) => resp.into_json::<Value>().context("invalid JSON response"),
            Err(ureq::Error::Status(code, resp)) => {
                let body = resp.into_string().unwrap_or_default();
                bail!("HTTP {code}: {body}");
            }
            Err(err) => bail!("request failed: {err}"),
        }
    }

    pub fn health(&self) -> Result<Value> {
        self.get_json("/api/health")
    }

    pub fn list_runs(&self) -> Result<Vec<Value>> {
        let v = self.get_json("/api/runs")?;
        Ok(v["runs"].as_array().cloned().unwrap_or_default())
    }

    pub fn list_projects(&self) -> Result<Vec<Value>> {
        let v = self.get_json("/api/projects")?;
        Ok(v["projects"].as_array().cloned().unwrap_or_default())
    }

    pub fn list_approvals(&self) -> Result<Vec<Value>> {
        let v = self.get_json("/api/approvals")?;
        Ok(v["approvals"].as_array().cloned().unwrap_or_default())
    }

    pub fn get_agents(&self, run_id: &str) -> Result<Vec<Value>> {
        let v = self.get_json(&format!("/api/runs/{run_id}/agents?after=0"))?;
        Ok(v["entries"].as_array().cloned().unwrap_or_default())
    }

    pub fn get_diff(&self, run_id: &str) -> Result<String> {
        let v = self.get_json(&format!("/api/runs/{run_id}/diff?scope=run"))?;
        Ok(v["diff"].as_str().unwrap_or("").to_string())
    }

    pub fn git_status(&self) -> Result<Value> {
        self.get_json("/api/git/status")
    }

    pub fn decide_approval(&self, id: &str, allow: bool) -> Result<Value> {
        let decision = if allow { "allow" } else { "deny" };
        self.post_json(&format!("/api/approvals/{id}/{decision}"), json!({}))
    }

    pub fn approve_run(&self, run_id: &str) -> Result<Value> {
        self.post_json(&format!("/api/runs/{run_id}/approve"), json!({}))
    }

    pub fn cancel_run(&self, run_id: &str) -> Result<Value> {
        self.post_json(&format!("/api/runs/{run_id}/cancel"), json!({ "mode": "graceful" }))
    }

    pub fn send_note(&self, run_id: &str, text: &str) -> Result<Value> {
        self.post_json(&format!("/api/runs/{run_id}/notes"), json!({ "to": "master", "text": text }))
    }

    pub fn create_run(&self, prompt: &str) -> Result<Value> {
        self.post_json("/api/runs", json!({ "prompt": prompt, "mode": "auto" }))
    }

    /// Subscribe to `/api/runs/{id}/stream` over SSE on a background thread.
    pub fn spawn_run_stream(
        &self,
        run_id: &str,
        agents_after: usize,
    ) -> (SseHandle, mpsc::UnboundedReceiver<SseMessage>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let client = self.clone();
        let run = run_id.to_string();

        std::thread::spawn(move || {
            let url = format!(
                "{}/api/runs/{run}/stream?after=0&agents_after={agents_after}",
                client.base_url
            );
            let agent = ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(4))
                .build();
            let req = client.apply_headers(agent.get(&url).set("Accept", "text/event-stream"));
            let resp = match req.call() {
                Ok(r) => r,
                Err(err) => {
                    let _ = tx.send(SseMessage::Error(err.to_string()));
                    return;
                }
            };
            let mut reader = BufReader::new(resp.into_reader());
            let mut frame = String::new();
            let mut line = String::new();
            while !stop_bg.load(Ordering::Relaxed) {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        if line == "\n" || line == "\r\n" {
                            if let Some(msg) = parse_sse_frame(&frame)
                                && tx.send(msg).is_err()
                            {
                                break;
                            }
                            frame.clear();
                        } else {
                            frame.push_str(&line);
                        }
                    }
                    Err(err) => {
                        if !stop_bg.load(Ordering::Relaxed) {
                            let _ = tx.send(SseMessage::Error(err.to_string()));
                        }
                        break;
                    }
                }
            }
        });

        (SseHandle { stop }, rx)
    }
}

pub fn parse_sse_frame(raw: &str) -> Option<SseMessage> {
    let mut event_name = "message";
    let mut id: Option<String> = None;
    let mut data_lines: Vec<&str> = Vec::new();
    for line in raw.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        if let Some(v) = line.strip_prefix("event:") {
            event_name = v.trim();
        } else if let Some(v) = line.strip_prefix("id:") {
            id = Some(v.trim().to_string());
        } else if let Some(v) = line.strip_prefix("data:") {
            data_lines.push(v.strip_prefix(' ').unwrap_or(v));
        }
    }
    if data_lines.is_empty() {
        return None;
    }
    let joined = data_lines.join("\n");
    let parsed: Value = serde_json::from_str(&joined).ok()?;
    match event_name {
        "agent" => Some(SseMessage::Agent(parsed)),
        "idle" => Some(SseMessage::Idle(
            parsed["phase"].as_str().unwrap_or("idle").to_string(),
        )),
        _ => Some(SseMessage::Event { id, data: parsed }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_agent_event_and_idle_sse_frames() {
        let agent = parse_sse_frame("event: agent\ndata: {\"kind\":\"text\",\"text\":\"hello\"}\n");
        assert!(matches!(agent, Some(SseMessage::Agent(v)) if v["text"] == "hello"));

        let ev = parse_sse_frame("event: event\nid: 7\ndata: {\"type\":\"done\"}\n");
        assert!(matches!(ev, Some(SseMessage::Event { id: Some(ref i), .. }) if i == "7"));

        let idle = parse_sse_frame("event: idle\ndata: {\"phase\":\"done\"}\n");
        assert!(matches!(idle, Some(SseMessage::Idle(ref p)) if p == "done"));
    }
}
