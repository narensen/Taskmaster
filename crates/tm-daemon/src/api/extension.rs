//! HTTP endpoints for the Taskmaster Manifest V3 Chrome Extension bridge.
//!
//! ```text
//! GET  /api/extension/status      connection state, connected tabs, config, install path
//! POST /api/extension/config      update enabled, paused, confirm_sensitive_actions, domain rules
//! GET  /api/extension/stream      SSE command stream from daemon -> Chrome extension
//! POST /api/extension/hello       extension reports version, browser, paused flag, open tabs
//! POST /api/extension/reply       extension submits JSON result for an in-flight command
//! POST /api/extension/command     dispatch a command directly (for UI diagnostics & tests)
//! GET  /api/extension/screen      latest or on-demand active tab screenshot for web & phone
//! ```

use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::stream::{self, Stream};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::chrome_extension::{
    ChromeExtensionHub, ExtensionConfigPatch, ExtensionHello, ExtensionReply,
    is_allowed_extension_origin,
};

use super::{App, Reply, fail, ok};

pub(super) fn check_origin(headers: &HeaderMap) -> Result<(), super::ApiError> {
    let origin = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|v| v.to_str().ok());
    if !is_allowed_extension_origin(origin) {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "extension bridge only accepts chrome-extension:// or loopback origins",
        ));
    }
    Ok(())
}

pub(super) async fn status(State(app): State<Arc<App>>) -> Reply {
    let hub = ChromeExtensionHub::global();
    let st = hub.status();
    let extension_dir = app.project().join("extension");
    let install_path = if extension_dir.join("manifest.json").exists() {
        Some(extension_dir.display().to_string())
    } else {
        None
    };
    ok(json!({
        "status": st,
        "install_path": install_path,
    }))
}

pub(super) async fn update_config(Json(patch): Json<ExtensionConfigPatch>) -> Reply {
    let hub = ChromeExtensionHub::global();
    let cfg = hub
        .update_config(patch)
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    ok(json!({
        "config": cfg,
        "status": hub.status(),
    }))
}

pub(super) async fn hello(headers: HeaderMap, Json(body): Json<ExtensionHello>) -> Reply {
    check_origin(&headers)?;
    let hub = ChromeExtensionHub::global();
    let st = hub
        .handle_hello(body)
        .map_err(|e| fail(StatusCode::CONFLICT, format!("{e:#}")))?;
    ok(json!({ "status": st }))
}

pub(super) async fn reply(headers: HeaderMap, Json(body): Json<ExtensionReply>) -> Reply {
    check_origin(&headers)?;
    let hub = ChromeExtensionHub::global();
    let matched = hub.handle_reply(body);
    ok(json!({ "matched": matched }))
}

/// From before 2.3, the first that reads a page beside its own scripts.
fn outdated(version: &str) -> bool {
    let mut parts = version.trim().split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) < (2, 3)
}

#[derive(Deserialize, Default)]
pub(super) struct StreamQuery {
    #[serde(default)]
    version: String,
    #[serde(default)]
    browser: String,
}

type SseBoxStream = Pin<Box<dyn Stream<Item = Result<SseEvent, Infallible>> + Send>>;

pub(super) async fn stream(
    headers: HeaderMap,
    Query(query): Query<StreamQuery>,
) -> Result<Response, super::ApiError> {
    check_origin(&headers)?;
    let hub = ChromeExtensionHub::global();
    if outdated(&query.version) {
        // Once while the daemon runs, however often Chrome reconnects.
        static TOLD: std::sync::Once = std::sync::Once::new();
        TOLD.call_once(|| {
            crate::notify::push_inbox(
                "extension_old",
                "Reload the Taskmaster extension",
                "Chrome still runs an older copy, which cannot check what was sent on many sites. Open chrome://extensions and press the reload arrow on Taskmaster Browser Bridge.",
                None,
            );
        });
    }
    let guard = hub.attach_stream(query.version, query.browser);
    let session_id = guard.session_id.clone();

    let hello_event = SseEvent::default()
        .event("connected")
        .data(json!({ "session_id": session_id }).to_string());

    let cmd_stream = stream::unfold(guard, |mut g| async move {
        let cmd = g.rx.recv().await?;
        let data = serde_json::to_string(&cmd).unwrap_or_else(|_| "{}".into());
        let ev = SseEvent::default().event("cmd").data(data);
        Some((Ok::<SseEvent, Infallible>(ev), g))
    });

    let combined: SseBoxStream =
        Box::pin(stream::once(async move { Ok::<SseEvent, Infallible>(hello_event) }).chain(cmd_stream));

    Ok(Sse::new(combined)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("ping"),
        )
        .into_response())
}

#[derive(Deserialize)]
pub(super) struct CommandBody {
    pub method: String,
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

pub(super) async fn command(Json(body): Json<CommandBody>) -> Reply {
    let method = body.method.trim();
    if method.is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "method is required"));
    }
    let hub = ChromeExtensionHub::global();
    let res = hub
        .call(method, body.params, body.timeout_ms)
        .await
        .map_err(|e| fail(StatusCode::BAD_GATEWAY, format!("{e:#}")))?;
    ok(json!({ "ok": true, "result": res }))
}

#[derive(Deserialize, Default)]
pub(super) struct ScreenQuery {
    #[serde(default)]
    fresh: Option<u8>,
}

pub(super) async fn screen(Query(q): Query<ScreenQuery>) -> Reply {
    let hub = ChromeExtensionHub::global();
    let want_fresh = q.fresh.unwrap_or(0) != 0;
    if want_fresh && hub.is_connected() {
        match hub
            .call("tabs.screenshot", json!({ "format": "jpeg", "quality": 70 }), Some(8_000))
            .await
        {
            Ok(val) => return ok(json!({ "ok": true, "frame": val })),
            Err(err) => {
                if let Some(cached) = hub.last_frame() {
                    return ok(json!({
                        "ok": true,
                        "frame": cached,
                        "stale": true,
                        "warning": format!("{err:#}"),
                    }));
                }
                return Err(fail(StatusCode::BAD_GATEWAY, format!("{err:#}")));
            }
        }
    }
    if let Some(cached) = hub.last_frame() {
        return ok(json!({ "ok": true, "frame": cached }));
    }
    if hub.is_connected() {
        let val = hub
            .call("tabs.screenshot", json!({ "format": "jpeg", "quality": 70 }), Some(8_000))
            .await
            .map_err(|e| fail(StatusCode::BAD_GATEWAY, format!("{e:#}")))?;
        return ok(json!({ "ok": true, "frame": val }));
    }
    Err(fail(
        StatusCode::NOT_FOUND,
        "Chrome extension is not connected and no tab screenshot is cached",
    ))
}

use futures_util::StreamExt as _;
