//! Extended git endpoints for coding threads: diff scopes, commits, branches, switching, and own-branch.

use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use serde::Deserialize;
use serde_json::json;

use super::code::{aside, known, one, threads};
use super::{App, Reply, ok};
use crate::code_threads::{DiffOpts, DiffScope, Diffed};

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct DiffQuery {
    turn: Option<usize>,
    path: Option<String>,
    of: Option<String>,
    rev: Option<String>,
    space: Option<String>,
    around: Option<usize>,
}

pub async fn diff(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Query(query): Query<DiffQuery>) -> Reply {
    let thread = one(&app, &id)?.view();
    let of = match query.of.as_deref().map(str::trim) {
        None | Some("") | Some("thread") => DiffScope::Thread,
        Some("loose") => DiffScope::Loose,
        Some("branch") => DiffScope::Branch,
        Some("commit") => DiffScope::Commit,
        Some(other) => {
            return ok(json!(Diffed {
                files: Vec::new(),
                patch: String::new(),
                cut: false,
                why: Some(format!("Unknown diff scope `{other}`.")),
                mark: String::new(),
            }));
        }
    };
    let space = query
        .space
        .as_deref()
        .is_some_and(|s| matches!(s.trim(), "1" | "true"));
    let opts = DiffOpts {
        of,
        rev: query.rev,
        turn: query.turn,
        path: query.path,
        space,
        around: query.around.unwrap_or(3),
    };
    aside(move || Ok(json!(crate::code_threads::diff_with_opts(&thread, &opts))))
        .await
        .and_then(ok)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct CommitsQuery {
    before: Option<String>,
}

pub async fn commits(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Query(query): Query<CommitsQuery>,
) -> Reply {
    let thread = one(&app, &id)?.view();
    aside(move || Ok(json!(crate::code_threads::commits(&thread, query.before.as_deref())?)))
        .await
        .and_then(ok)
}

#[derive(Deserialize)]
pub struct RootQuery {
    root: PathBuf,
}

pub async fn project_branches(State(app): State<Arc<App>>, Query(query): Query<RootQuery>) -> Reply {
    let threads = threads(&app)?;
    known(&app, &threads, &query.root)?;
    aside(move || Ok(json!(crate::code_threads::branches(&query.root)?)))
        .await
        .and_then(ok)
}

pub async fn thread_branches(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let thread = one(&app, &id)?.view();
    aside(move || Ok(json!(crate::code_threads::branches(&thread.cwd)?)))
        .await
        .and_then(ok)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct SwitchBranch {
    name: String,
    create: bool,
    from: Option<String>,
}

pub async fn switch_branch(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<SwitchBranch>,
) -> Reply {
    let threads = threads(&app)?;
    one(&app, &id)?;
    let branch = aside(move || threads.switch_branch(&id, &body.name, body.create, body.from.as_deref())).await?;
    ok(json!({ "branch": branch }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct OwnBranch {
    name: Option<String>,
}

pub async fn own_branch(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<OwnBranch>,
) -> Reply {
    let threads = threads(&app)?;
    one(&app, &id)?;
    let thread = aside(move || threads.own_branch(&id, body.name.as_deref())).await?;
    ok(json!({ "thread": thread }))
}
