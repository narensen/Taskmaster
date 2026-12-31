//! The project's own commands in a coding thread: test, dev server, setup. Each runs in a terminal of the thread.
//!
//! ```text
//! GET    /api/code/threads/{id}/actions          what can be run, and the thread's terminals
//! POST   /api/code/threads/{id}/actions          {id?, name, command, long, setup} keep one of the person's own; DELETE /{action}
//! POST   /api/code/threads/{id}/actions/{action} {hash} run it; `hash` says which command the person saw and allows
//! ```

use std::path::Path;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};

use super::code::{aside, one};
use super::terms::{SpawnActionSpec, thread_place};
use super::{ApiError, App, Reply, fail, ok};
use crate::code_threads::Thread;
use crate::project_config::{self as config, ProjectAction, ResolvedAction};

/// The setup command of `taskmaster.yaml`, as an action like any other.
const SETUP: &str = "tm:setup";

fn actions(project: &Path, cwd: &Path) -> Vec<ResolvedAction> {
    let (mut all, _) = config::resolved_actions(project, Some(cwd));
    if let Some(setup) = config::load(project).ok().flatten().and_then(|l| l.config.setup).filter(|s| !s.trim().is_empty()) {
        let action = ProjectAction { id: SETUP.into(), name: "Setup".into(), command: setup, run_on_worktree_create: true, ..Default::default() };
        all.insert(0, config::resolved(project, action, "taskmaster.yaml"));
    }
    for action in config::t3_actions(project).map(|(a, _)| a).unwrap_or_default() {
        if !all.iter().any(|a| a.id == action.id) {
            all.push(config::resolved(project, action, "t3.json"));
        }
    }
    // The person cannot see through an old name for it.
    for action in &mut all {
        if action.id == "tm:preview" {
            action.name = "Dev server".into();
        }
    }
    all
}

pub async fn list(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let thread = one(&app, &id)?.view();
    let terminals = app.terms.of_thread(&id);
    let actions = aside(move || Ok(actions(&thread.project, &thread.cwd))).await?;
    ok(json!({ "actions": actions, "terminals": terminals }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Own {
    id: Option<String>,
    name: String,
    command: String,
    /// It stays, like a dev server.
    long: bool,
    /// Runs by itself in the folder of a new branch.
    setup: bool,
}

pub async fn keep(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<Own>) -> Reply {
    let thread = one(&app, &id)?.view();
    let (name, command) = (body.name.trim().to_string(), body.command.trim().to_string());
    if name.is_empty() || command.is_empty() || name.len() > 80 || command.len() > 4000 {
        return Err(fail(StatusCode::BAD_REQUEST, "It needs a name and a command."));
    }
    aside(move || {
        let mut extras = config::load_extras(&thread.project);
        let own = match body.id {
            Some(id) => id,
            None => format!("own-{}", crate::secret::random_hex(4)?),
        };
        let action = ProjectAction { id: own.clone(), name, command: command.clone(), async_run: body.long, run_on_worktree_create: body.setup, stop_on_settle: body.long, ..Default::default() };
        match extras.actions.iter_mut().find(|a| a.id == own) {
            Some(old) => *old = action,
            None => extras.actions.push(action),
        }
        config::save_extras(&thread.project, &extras)?;
        // The person wrote it, so it may run.
        config::trust_action(&thread.project, &own, &command)?;
        Ok(json!({ "id": own }))
    })
    .await
    .and_then(ok)
}

pub async fn drop(State(app): State<Arc<App>>, UrlPath((id, action)): UrlPath<(String, String)>) -> Reply {
    let thread = one(&app, &id)?.view();
    aside(move || {
        let mut extras = config::load_extras(&thread.project);
        let before = extras.actions.len();
        extras.actions.retain(|a| a.id != action);
        if extras.actions.len() == before {
            anyhow::bail!("this one is named in a file of the project, so take it out there");
        }
        config::save_extras(&thread.project, &extras)?;
        Ok(json!({ "ok": true }))
    })
    .await
    .and_then(ok)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Run {
    hash: Option<String>,
}

pub async fn run(State(app): State<Arc<App>>, UrlPath((id, action)): UrlPath<(String, String)>, Json(body): Json<Run>) -> Reply {
    let thread = one(&app, &id)?.view();
    let (project, cwd) = (thread.project.clone(), thread.cwd.clone());
    let action = aside(move || {
        let Some(found) = actions(&project, &cwd).into_iter().find(|a| a.id == action) else {
            anyhow::bail!("there is no such command any more");
        };
        if !found.trusted {
            // A command out of the repository runs only when the person has seen exactly this one.
            if body.hash.as_deref() != Some(found.hash.as_str()) {
                anyhow::bail!("the command is not the one you saw. Look at it again");
            }
            config::trust_action(&project, &found.id, &found.command)?;
        }
        Ok(found)
    })
    .await?;
    let terminal = spawn(&app, &thread, action).await?;
    ok(json!({ "terminal": terminal }))
}

async fn spawn(app: &Arc<App>, thread: &Thread, action: ResolvedAction) -> Result<Value, ApiError> {
    let Ok(resolved) = thread_place(app, &thread.id)? else {
        return Err(fail(StatusCode::CONFLICT, "Its folder is not there."));
    };
    let long = action.kind == "long_lived";
    let port = if long { crate::preview::free_port().await } else { None };
    let view = app.terms.spawn_action_pty(SpawnActionSpec {
        resolved,
        action_id: action.id,
        action_name: action.name,
        command: action.command,
        kind: if long { "long_lived" } else { "finite" },
        stop_on_settle: false,
        preview_url: action.preview_url,
        auto_open_preview: action.auto_open_preview,
        port,
    })?;
    if let (Ok(threads), Some(term)) = (super::code::threads(app), view["id"].as_str().map(str::to_string)) {
        threads.running(&thread.id, true);
        let (app, id) = (Arc::clone(app), thread.id.clone());
        tokio::spawn(async move {
            app.terms.over(&term).await;
            threads.running(&id, false);
        });
    }
    Ok(view)
}

/// A new branch has a folder of its own: run what the project wants there, as far as the person allowed it before.
pub(super) async fn set_up(app: &Arc<App>, thread: &Thread) {
    let (project, cwd) = (thread.project.clone(), thread.cwd.clone());
    let wanted = tokio::task::spawn_blocking(move || actions(&project, &cwd).into_iter().filter(|a| a.run_on_worktree_create && a.trusted).collect::<Vec<_>>()).await.unwrap_or_default();
    for action in wanted {
        let _ = spawn(app, thread, action).await;
    }
}
