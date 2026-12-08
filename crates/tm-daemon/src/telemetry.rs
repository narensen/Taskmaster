//! Anonymous counts. Off until the settings file says otherwise.
//!
//! A prompt, a path, and a file are never included. When it is on, the daemon writes
//! one line to its log. It sends that count only when `TASKMASTER_TELEMETRY_URL` is an
//! `https://` address. With no address, nothing leaves the machine.

use std::path::Path;
use std::time::Duration;

use serde_json::json;

use crate::settings::Settings;

pub fn record(project: &Path, kind: &str) {
    let settings = Settings::load(project).unwrap_or_default();
    if !settings.telemetry.enabled {
        return;
    }
    let kind = kind.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(40).collect::<String>();
    if kind.is_empty() {
        return;
    }
    crate::log::note(&format!("telemetry {kind}"));
    let Ok(url) = std::env::var("TASKMASTER_TELEMETRY_URL") else { return };
    if !url.starts_with("https://") || url.len() > 300 {
        return;
    }
    let body = json!({ "kind": kind, "version": env!("CARGO_PKG_VERSION") }).to_string();
    std::thread::spawn(move || {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(5)).build();
        let _ = agent.post(&url).set("content-type", "application/json").set("user-agent", "taskmaster").send_string(&body);
    });
}

/// Export an OTLP/JSON (`resourceSpans`) trace compliant with OpenTelemetry GenAI semantic conventions.
/// Runs stay strictly local until a person explicitly requests or downloads this export.
pub fn export_otel_trace(
    run_id: &str,
    phase: &str,
    entries: &[tm_core::LedgerEntry],
) -> serde_json::Value {
    let mut trace_bytes = [0u8; 16];
    for (i, b) in run_id.as_bytes().iter().take(16).enumerate() {
        trace_bytes[i] = *b;
    }
    let trace_id: String = trace_bytes.iter().map(|b| format!("{b:02x}")).collect();
    let spans: Vec<serde_json::Value> = entries
        .iter()
        .enumerate()
        .map(|(idx, e)| {
            let span_id = format!("{:016x}", (idx as u64).saturating_add(1));
            let ns = ((idx as u64) + 1) * 1_000_000_000;
            let dur_ns = ((e.seconds * 1_000_000_000.0).max(1_000_000.0)) as u64;
            let model_name = e.model_used.as_deref().or(e.model.as_deref()).unwrap_or("");
            json!({
                "traceId": trace_id,
                "spanId": span_id,
                "name": format!("taskmaster.{}:{}", e.role.name(), e.harness),
                "kind": 1,
                "startTimeUnixNano": ns.to_string(),
                "endTimeUnixNano": ns.saturating_add(dur_ns).to_string(),
                "attributes": [
                    { "key": "gen_ai.system", "value": { "stringValue": e.harness } },
                    { "key": "gen_ai.request.model", "value": { "stringValue": model_name } },
                    { "key": "gen_ai.usage.input_tokens", "value": { "intValue": (e.input as i64).to_string() } },
                    { "key": "gen_ai.usage.output_tokens", "value": { "intValue": (e.output as i64).to_string() } },
                    { "key": "gen_ai.usage.cache_read_tokens", "value": { "intValue": (e.cache_read as i64).to_string() } },
                    { "key": "mcp.calls", "value": { "intValue": (e.mcp_calls.unwrap_or(0) as i64).to_string() } },
                    { "key": "mcp.reply_bytes", "value": { "intValue": (e.mcp_reply_bytes.unwrap_or(0) as i64).to_string() } },
                    { "key": "taskmaster.role", "value": { "stringValue": e.role.name() } },
                    { "key": "taskmaster.page", "value": { "stringValue": e.page.as_deref().unwrap_or("") } },
                    { "key": "taskmaster.cost_usd", "value": { "doubleValue": e.cost_usd.unwrap_or(0.0) } },
                    { "key": "taskmaster.ok", "value": { "boolValue": e.ok } }
                ],
                "status": { "code": if e.ok { 1 } else { 2 } }
            })
        })
        .collect();
    json!({
        "resourceSpans": [{
            "resource": {
                "attributes": [
                    { "key": "service.name", "value": { "stringValue": "taskmaster" } },
                    { "key": "service.version", "value": { "stringValue": env!("CARGO_PKG_VERSION") } },
                    { "key": "taskmaster.run_id", "value": { "stringValue": run_id } },
                    { "key": "taskmaster.run_phase", "value": { "stringValue": phase } }
                ]
            },
            "scopeSpans": [{
                "scope": { "name": "taskmaster.genai", "version": env!("CARGO_PKG_VERSION") },
                "spans": spans
            }]
        }]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_otel_genai_resource_spans() {
        let trace = export_otel_trace("run-test", "done", &[]);
        assert!(trace["resourceSpans"].is_array());
        assert_eq!(trace["resourceSpans"][0]["resource"]["attributes"][2]["value"]["stringValue"], "run-test");
    }
}
