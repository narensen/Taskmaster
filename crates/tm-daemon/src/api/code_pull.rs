//! HTTP handlers for shipping (commit, push, pull request), drafting words, and GitHub pull requests.

use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use serde::Deserialize;
use serde_json::json;

use super::code::{aside, known, no, one, threads};
use super::{App, Reply, ok};
use crate::code_threads::pull::{MergeRequest, ReplyRequest, list_open_pulls};
use crate::code_threads::ship::{ShipRequest, WordsRequest};

/// `POST /api/code/threads/{id}/ship`
pub async fn ship(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<ShipRequest>) -> Reply {
    let threads = threads(&app)?;
    one(&app, &id)?;
    threads.ship(&id, body).map_err(no)?;
    ok(json!({ "ok": true }))
}

/// `DELETE /api/code/threads/{id}/ship`
pub async fn clear_or_stop_ship(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let threads = threads(&app)?;
    one(&app, &id)?;
    aside(move || threads.clear_or_stop_ship(&id)).await?;
    ok(json!({ "ok": true }))
}

/// `POST /api/code/threads/{id}/words`
pub async fn words(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<WordsRequest>) -> Reply {
    let threads = threads(&app)?;
    one(&app, &id)?;
    let reply = threads.words(&id, body).await.map_err(no)?;
    ok(json!(reply))
}

/// `GET /api/code/threads/{id}/pull`
pub async fn pull(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let threads = threads(&app)?;
    one(&app, &id)?;
    let reply = aside(move || threads.pull(&id, false)).await?;
    ok(json!(reply))
}

#[derive(Deserialize)]
pub struct JobQuery {
    job: String,
}

/// `GET /api/code/threads/{id}/pull/log?job=<id>`
pub async fn pull_log(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Query(query): Query<JobQuery>) -> Reply {
    let threads = threads(&app)?;
    one(&app, &id)?;
    let log = aside(move || threads.pull_job_log(&id, &query.job)).await?;
    ok(json!(log))
}

/// `POST /api/code/threads/{id}/pull/merge`
pub async fn pull_merge(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<MergeRequest>) -> Reply {
    let threads = threads(&app)?;
    one(&app, &id)?;
    let reply = aside(move || threads.pull_merge(&id, body)).await?;
    ok(json!(reply))
}

/// `POST /api/code/threads/{id}/pull/ready`
pub async fn pull_ready(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let threads = threads(&app)?;
    one(&app, &id)?;
    let reply = aside(move || threads.pull_ready(&id)).await?;
    ok(json!(reply))
}

/// `POST /api/code/threads/{id}/pull/reply`
pub async fn pull_reply(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<ReplyRequest>) -> Reply {
    let threads = threads(&app)?;
    one(&app, &id)?;
    let reply = aside(move || threads.pull_reply(&id, body)).await?;
    ok(json!(reply))
}

#[derive(Deserialize)]
pub struct WatchBody {
    on: bool,
}

/// `POST /api/code/threads/{id}/pull/watch`
pub async fn pull_watch(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<WatchBody>) -> Reply {
    let threads = threads(&app)?;
    one(&app, &id)?;
    let on = threads.pull_watch(&id, body.on).map_err(no)?;
    ok(json!({ "ok": true, "watch": on }))
}

#[derive(Deserialize)]
pub struct PullsQuery {
    root: PathBuf,
}

/// `GET /api/code/pulls?root=<project>`
pub async fn pulls(State(app): State<Arc<App>>, Query(query): Query<PullsQuery>) -> Reply {
    let threads = threads(&app)?;
    known(&app, &threads, &query.root)?;
    let root = query.root;
    let reply = aside(move || Ok(list_open_pulls(&root))).await?;
    ok(json!(reply))
}
