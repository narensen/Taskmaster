//! Only execute the CLI sources compiled into this binary, never code in the selected project.
use super::{App, Reply, fail, ok};
use axum::{Json, extract::State, http::StatusCode};
use serde_json::Value;
use std::{path::Path, process::Stdio, sync::Arc, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, sync::Semaphore};

const LIBRARY: &str = include_str!("../../../../scripts/research/library/library.py");
const REPORT: &str = include_str!("../../../../scripts/swarm/report.py");
const HANDOFF: &str = include_str!("../../../../scripts/handoff/handoff.py");
const ADAPTER: &str = include_str!("../../../../scripts/workspace_api.py");
static TRANSFER: Semaphore = Semaphore::const_new(1);
static READERS: Semaphore = Semaphore::const_new(4);

async fn run(tool: &str, source: &str, project: &Path, req: Value) -> Reply {
    let transfer = tool == "handoff" && req["action"] == "transfer";
    let _permit = if transfer { &TRANSFER } else { &READERS }.try_acquire()
        .map_err(|_| fail(StatusCode::TOO_MANY_REQUESTS, "Workspace busy. Try again shortly."))?;
    let source = source.split_once("if __name__ ==").expect("CLI entry point").0;
    let mut child = Command::new("python3")
        .args(["-I", "-c", &format!("{source}\n{ADAPTER}"), tool]).arg(project)
        .current_dir("/").kill_on_drop(true)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "Python 3 is required on the host."))?;
    let input = req.to_string();
    let result = tokio::time::timeout(Duration::from_secs(if transfer { 3600 } else { 45 }), async {
        child.stdin.take().unwrap().write_all(input.as_bytes()).await?;
        child.wait_with_output().await
    }).await.map_err(|_| fail(StatusCode::GATEWAY_TIMEOUT, "Workspace operation timed out. Check the destination before retrying."))?
        .map_err(|_| fail(StatusCode::INTERNAL_SERVER_ERROR, "Could not run the workspace tool."))?;
    if !result.status.success() {
        let message = match tool {
            "research" => "Check the paper IDs, library access and arXiv connection for online requests.",
            "handoff" if transfer => "Transfer failed. Check for uncommitted changes, SSH access and an unused destination.",
            "handoff" => "Check handoff-targets.json. Each target needs project, name, host, script and destination.",
            _ => "Could not read the project's run ledgers.",
        };
        return Err(fail(StatusCode::BAD_REQUEST, message));
    }
    ok(serde_json::from_slice(&result.stdout).map_err(|_| fail(StatusCode::BAD_GATEWAY, "Invalid workspace response."))?)
}

pub(super) async fn research(State(app): State<Arc<App>>, Json(req): Json<Value>) -> Reply {
    run("research", LIBRARY, &app.project(), req).await
}
pub(super) async fn report(State(app): State<Arc<App>>, Json(req): Json<Value>) -> Reply {
    run("swarm", REPORT, &app.project(), req).await
}
pub(super) async fn handoff(State(app): State<Arc<App>>, Json(req): Json<Value>) -> Reply {
    run("handoff", HANDOFF, &app.project(), req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn workspace_embedded_report_reads_fixture_and_rejects_unapproved_transfers() {
        let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/swarm/fixtures/sample_project");
        let response = run("swarm", REPORT, &project, json!({})).await.unwrap_or_else(|e| panic!("{}", e.1));
        let bytes = axum::body::to_bytes(response.into_body(), 100_000).await.unwrap();
        let report: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(report["runs"].as_array().unwrap().len(), 3);
        assert!(report["rows"].as_array().unwrap().len() > 1);
        assert!(run("handoff", HANDOFF, &project, json!({"action":"transfer","host":"example.invalid"})).await.is_err());
        assert!(run("research", LIBRARY, &project, json!({"action":"save","ids":["1706.03762"]})).await.is_err());
    }
}
