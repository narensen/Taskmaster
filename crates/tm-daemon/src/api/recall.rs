//! The long memory, for the person whose it is.
//!
//! ```text
//! GET    /api/memory/long               where it is, how full, what is in it; or where it could be
//! POST   /api/memory/long               one of `place` + `limit_gb`, `declined`, `off`, `add_folder`, `remove_folder`
//! GET    /api/memory/long/search?q=     the nearest passages; without `q` the newest records
//! GET    /api/memory/long/items/{id}    a whole record; DELETE forgets it for good
//! POST   /api/memory/long/forget-all    `sure: true`
//! POST   /api/memory/long/model         fetch the small model that reads for meaning
//! ```

use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::json;

use super::everyday::{aside, fetch, fetching};
use super::{ApiError, App, Reply, fail, ok};
use crate::long_memory::{Ask, LongMemory, meaning};

fn memory() -> Result<Arc<LongMemory>, ApiError> {
    LongMemory::global().cloned().ok_or_else(|| fail(StatusCode::SERVICE_UNAVAILABLE, "There is no home folder to keep a memory for."))
}

fn bad(err: anyhow::Error) -> ApiError {
    fail(StatusCode::BAD_REQUEST, format!("{err:#}"))
}

pub(super) async fn status() -> Reply {
    let memory = memory()?;
    let mut out = aside(move || memory.status()).await?;
    let slot = fetching().lock().unwrap();
    if slot.model == meaning::SUGGESTED {
        out["fetching"] = json!(*slot);
    }
    drop(slot);
    ok(out)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct Change {
    place: Option<String>,
    limit_gb: Option<u64>,
    declined: bool,
    off: bool,
    add_folder: Option<String>,
    remove_folder: Option<String>,
}

pub(super) async fn change(State(_): State<Arc<App>>, Json(body): Json<Change>) -> Reply {
    let me = memory()?;
    aside(move || {
        if let Some(place) = &body.place {
            me.set_up(place, body.limit_gb.unwrap_or(5))?;
        }
        if let Some(folder) = &body.add_folder {
            me.add_folder(folder)?;
        }
        if let Some(folder) = &body.remove_folder {
            me.remove_folder(folder)?;
        }
        if body.declined {
            me.decline()?;
        }
        if body.off {
            me.turn_off()?;
        }
        Ok(())
    })
    .await?
    .map_err(bad)?;
    status().await
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct Look {
    q: String,
    kind: Option<String>,
    before: Option<u64>,
}

pub(super) async fn search(Query(look): Query<Look>) -> Reply {
    let me = memory()?;
    let hits = aside(move || {
        let kind = look.kind.filter(|k| !k.is_empty());
        let query: String = look.q.trim().chars().take(400).collect();
        if query.is_empty() {
            return me.newest(kind.as_deref(), look.before, 30);
        }
        me.find(Ask { query, kind, limit: 20, ..Default::default() }, Duration::from_secs(4))
    })
    .await?
    .map_err(bad)?;
    ok(json!({ "hits": hits }))
}

pub(super) async fn item(UrlPath(id): UrlPath<i64>) -> Reply {
    let me = memory()?;
    let (item, texts) = aside(move || me.item(id, None)).await?.map_err(bad)?.ok_or_else(|| fail(StatusCode::NOT_FOUND, "That is not in the memory any more."))?;
    ok(json!({ "item": item, "texts": texts }))
}

pub(super) async fn forget(UrlPath(id): UrlPath<i64>) -> Reply {
    let me = memory()?;
    ok(json!({ "forgotten": aside(move || me.forget_item(id)).await?.map_err(bad)? }))
}

#[derive(Deserialize)]
pub(super) struct Sure {
    sure: bool,
}

pub(super) async fn forget_all(Json(body): Json<Sure>) -> Reply {
    if !body.sure {
        return Err(fail(StatusCode::BAD_REQUEST, "Say that you are sure."));
    }
    let me = memory()?;
    aside(move || me.forget_all()).await?.map_err(bad)?;
    status().await
}

pub(super) async fn fetch_model() -> Reply {
    fetch(meaning::SUGGESTED)
}
