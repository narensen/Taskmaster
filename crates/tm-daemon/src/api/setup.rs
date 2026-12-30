//! Installing, updating and signing in to harness CLIs from the app.
//!
//! ```text
//! GET  /api/setup                              every provider's and runtime's state, and the latest jobs
//! POST /api/setup/providers/{id}/{action}      install | update | login; returns the job
//! POST /api/setup/runtimes/{id}/install        node | bun | python
//! GET  /api/setup/jobs/{id}                    one job: steps, output, sign-in address and code
//! GET  /api/setup/jobs/{id}/stream             the same, sent again on every change (server-sent events)
//! POST /api/setup/jobs/{id}/input              {text?, key?} typed into a running sign-in screen
//! POST /api/setup/jobs/{id}/cancel
//! ```
//!
//! The commands come from `tm_harness::setup`; a request only names a provider or runtime
//! and an action from a fixed set. `stream`, like a run's stream, takes `?token=`.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use futures_util::stream::{self, Stream};
use serde::Deserialize;
use serde_json::json;
use tm_harness::pty::Key;
use tm_harness::setup::Action;

use super::{App, ApiError, Reply, accepted, fail, ok};
use crate::jobs::{MAX_INPUT, StartError, Target};

pub async fn overview(State(app): State<Arc<App>>, Query(query): Query<HashMap<String, String>>) -> Reply {
    let fresh = query.get("fresh").is_some_and(|v| v == "1" || v == "true");
    let (providers, runtimes) = if fresh {
        tokio::join!(
            tm_harness::setup::provider_statuses_fresh(),
            tm_harness::setup::runtime_statuses_fresh(),
        )
    } else {
        tokio::join!(
            tm_harness::setup::provider_statuses(),
            tm_harness::setup::runtime_statuses(),
        )
    };
    ok(json!({ "providers": providers, "runtimes": runtimes, "jobs": app.jobs.latest() }))
}

fn started(result: Result<crate::jobs::JobView, StartError>) -> Reply {
    match result {
        Ok(view) => accepted(json!(view)),
        Err(StartError::NotApplicable(why)) => Err(fail(StatusCode::CONFLICT, why)),
        Err(StartError::Busy(id)) => Err(ApiError(StatusCode::CONFLICT, format!("another job for this is still running: {id}"))),
    }
}

pub async fn provider_action(State(app): State<Arc<App>>, UrlPath((id, action)): UrlPath<(String, String)>) -> Reply {
    if !tm_harness::HARNESSES.contains(&id.as_str()) && !tm_harness::setup::can_install_provider(&id) {
        return Err(fail(StatusCode::NOT_FOUND, format!("no provider `{id}`")));
    }
    let Some(action) = Action::parse(&action) else {
        return Err(fail(StatusCode::NOT_FOUND, format!("no action `{action}`: use install, update or login")));
    };
    app.forget_provider(&id);
    started(app.jobs.start(Target::Provider(&id), action))
}

#[derive(Deserialize)]
pub struct ApiKeyBody {
    api_key: String,
}

/// Save or clear an API key for an API-backed provider (such as `openrouter`).
/// The key is persisted with `0600` permissions and registered for log redaction; never returned.
pub async fn set_provider_key(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<ApiKeyBody>,
) -> Reply {
    if id != "openrouter" {
        return Err(fail(StatusCode::NOT_FOUND, format!("provider `{id}` does not use an API key")));
    }
    let trimmed = body.api_key.trim();
    if !trimmed.is_empty() {
        crate::secrets::register_secret(trimmed);
    }
    tm_harness::openrouter::save_api_key(trimmed)
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    app.forget_provider(&id);
    ok(json!({ "ok": true, "configured": tm_harness::openrouter::has_api_key() }))
}

#[derive(Deserialize)]
pub struct EndpointBody {
    base_url: String,
    #[serde(default)]
    api_key: Option<String>,
}

/// Configure a custom OpenAI-compatible base URL (such as local Ollama or LM Studio)
/// and optionally persist an API key alongside it.
pub async fn set_provider_endpoint(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<EndpointBody>,
) -> Reply {
    if id != "openrouter" {
        return Err(fail(StatusCode::NOT_FOUND, format!("provider `{id}` does not use a custom endpoint")));
    }
    tm_harness::openrouter::save_base_url(&body.base_url)
        .map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
    if let Some(key) = body.api_key {
        let trimmed = key.trim();
        if !trimmed.is_empty() {
            crate::secrets::register_secret(trimmed);
        }
        tm_harness::openrouter::save_api_key(trimmed)
            .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    }
    app.forget_provider(&id);
    ok(json!({
        "ok": true,
        "base_url": tm_harness::openrouter::load_base_url(),
        "configured": tm_harness::openrouter::has_api_key(),
    }))
}

/// Probe localhost ports for popular zero-CLI local LLM servers (Ollama & LM Studio)
/// with a tight 150ms TCP timeout so offline machines never block.
pub async fn local_llms() -> Reply {
    async fn reachable(addr: &str) -> bool {
        tokio::time::timeout(Duration::from_millis(150), tokio::net::TcpStream::connect(addr)).await.is_ok_and(|r| r.is_ok())
    }
    let (ollama, lm_studio) = tokio::join!(reachable("127.0.0.1:11434"), reachable("127.0.0.1:1234"));
    let mut endpoints = Vec::new();
    if ollama {
        endpoints.push(json!({ "id": "ollama", "name": "Ollama (Local)", "base_url": "http://127.0.0.1:11434/v1" }));
    }
    if lm_studio {
        endpoints.push(json!({ "id": "lmstudio", "name": "LM Studio (Local)", "base_url": "http://127.0.0.1:1234/v1" }));
    }
    ok(json!({
        "active_base_url": tm_harness::openrouter::load_base_url(),
        "endpoints": endpoints,
    }))
}

pub async fn runtime_install(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    if tm_harness::setup::runtime(&id).is_none() {
        return Err(fail(StatusCode::NOT_FOUND, format!("no runtime `{id}`")));
    }
    tm_harness::setup::forget_runtime_statuses();
    started(app.jobs.start(Target::Runtime(&id), Action::Install))
}

pub async fn job(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let job = app.jobs.get(&id).ok_or_else(|| fail(StatusCode::NOT_FOUND, format!("no job `{id}`")))?;
    ok(json!(job.view()))
}

#[derive(Deserialize)]
pub struct InputBody {
    text: Option<String>,
    key: Option<String>,
}

pub async fn input(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<InputBody>) -> Reply {
    let job = app.jobs.get(&id).ok_or_else(|| fail(StatusCode::NOT_FOUND, format!("no job `{id}`")))?;
    let view = job.view();
    if view.action != Action::Login {
        return Err(fail(StatusCode::CONFLICT, "only a sign-in reads what is typed"));
    }
    let text = body.text.as_deref().filter(|t| !t.is_empty());
    if text.is_some_and(|t| t.len() > MAX_INPUT || t.chars().any(|c| c.is_control())) {
        return Err(fail(StatusCode::BAD_REQUEST, format!("type at most {MAX_INPUT} characters, with no control keys")));
    }
    let key = match body.key.as_deref() {
        None => None,
        Some(name) => Some(Key::parse(name).ok_or_else(|| fail(StatusCode::BAD_REQUEST, format!("no key `{name}`")))?),
    };
    if text.is_none() && key.is_none() {
        return Err(fail(StatusCode::BAD_REQUEST, "send text, a key, or both"));
    }
    job.input(text, key).map_err(|err| fail(StatusCode::CONFLICT, format!("{err:#}")))?;
    ok(json!({ "ok": true }))
}

pub async fn cancel(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let job = app.jobs.get(&id).ok_or_else(|| fail(StatusCode::NOT_FOUND, format!("no job `{id}`")))?;
    job.cancel();
    ok(json!(job.view()))
}

pub async fn stream_job(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>, ApiError> {
    if app.identify_any(&headers, query.get("token").map(String::as_str)).is_none() {
        return Err(fail(StatusCode::UNAUTHORIZED, "a token is required"));
    }
    let job = app.jobs.get(&id).ok_or_else(|| fail(StatusCode::NOT_FOUND, format!("no job `{id}`")))?;
    let changed = job.subscribe();
    // The state now, then again after each change, until the job has finished.
    let events = stream::unfold((job, changed, true, false), |(job, mut changed, first, over)| async move {
        if over {
            return None;
        }
        if !first {
            // At most ten frames a second: a progress bar redraws far more often.
            tokio::time::sleep(Duration::from_millis(100)).await;
            let _ = tokio::time::timeout(Duration::from_secs(15), changed.changed()).await;
        }
        let view = job.view();
        let finished = view.state != "running";
        let event = SseEvent::default().event("job").data(serde_json::to_string(&view).unwrap_or_default());
        Some((Ok(event), (job, changed, false, finished)))
    });
    Ok(Sse::new(events).keep_alive(KeepAlive::default()))
}
