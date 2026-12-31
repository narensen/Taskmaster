//! Preview looking-glass endpoint for a coding thread.
//!
//! ```text
//! POST /api/code/threads/{id}/look   {url} -> {url, origin}
//! ```

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::json;

use super::code::one;
use super::{App, Reply, fail, ok};

#[derive(Deserialize)]
pub struct OpenLook {
    url: String,
}

pub async fn open(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<OpenLook>) -> Reply {
    one(&app, &id)?;
    let forbidden = daemon_ports(&app);
    let opened = app
        .look
        .open(&id, &body.url, &forbidden)
        .await
        .map_err(|msg| fail(StatusCode::BAD_REQUEST, msg))?;
    ok(json!({
        "url": opened.url,
        "origin": opened.origin,
    }))
}

fn daemon_ports(app: &App) -> Vec<u16> {
    let mut ports = vec![app.addr.port()];
    if let Some((addr, _)) = app.network.lock().unwrap().as_ref() {
        ports.push(addr.port());
    }
    if let Some(link) = app.phone_link.lock().unwrap().as_ref() {
        ports.extend(link.ports());
    }
    ports
}
