//! Coding threads over HTTP. What a thread is and does is in `code_threads`.
//!
//! ```text
//! GET    /api/code                         projects, threads and engines that can take part
//! GET    /api/code/events                  every thread as it changes state, as server-sent events
//! POST   /api/code/projects                {path}; DELETE ?path= takes it off the list
//! GET    /api/code/find?root=&q=           files and names for `@`; with `about=1` the files a request is about
//! GET    /api/code/search?q=               what was said in any thread
//! POST   /api/code/threads                 start one, with its first message
//! PATCH  /api/code/threads/{id}            title, engine, model, effort, mode, pinned, done, unread, sleeps
//! DELETE /api/code/threads/{id}?sure=1
//! GET    /api/code/threads/{id}/stream     the last entries, then each change; with `list=1` also /events
//! GET    /api/code/threads/{id}/log?before= older entries, ?after= from one entry on; /entries/{n} one of them, whole
//! POST   /api/code/threads/{id}/say        {text, files, now}
//! POST   /api/code/threads/{id}/stop
//! POST   /api/code/threads/{id}/asks/{ask} {yes, all, always, why, said}
//! POST   /api/code/threads/{id}/compact    make the engine's memory of it shorter
//! POST   /api/code/threads/{id}/rewind     {turn, files}, or {undo}: take back a message and what came after it
//! POST   /api/code/threads/{id}/split      {turn} go on from there in a second thread
//! POST   /api/code/threads/{id}/later      {on} go on by itself when the limit is over
//! GET    /api/code/engine?engine=&root=    what an engine can do there: commands, skills, models, limits
//! DELETE /api/code/threads/{id}/queue/{at} take a waiting message back; POST {to, was} puts it elsewhere
//! GET    /api/code/threads/{id}/diff?turn=&path=
//! POST   /api/code/threads/{id}/restore    {turn, undo}
//! GET    /api/code/threads/{id}/git        POST /commit, /merge, /update, /pull-request
//! GET    /api/code/threads/{id}/tree?path= one folder; /file?path= a text, POST {path, text, was}; /picture?path=
//! POST   /api/code/attach                  {name, data} a file for the next message, base64
//! POST   /mcp/code                         the tools of the agent in a thread, with that thread's own token
//! ```

use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use futures_util::stream::{self, Stream};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast::{self, error::RecvError};

use super::{ApiError, App, Reply, fail, ok};
use crate::code_threads::{Answer, Change, Commit, New, Open, Said, Threads, files};

/// A picture or a log; a whole video is not for a coding agent.
const ATTACH: usize = 12 * 1024 * 1024;

pub(super) fn threads(app: &App) -> Result<Arc<Threads>, ApiError> {
    app.code.clone().ok_or_else(|| fail(StatusCode::SERVICE_UNAVAILABLE, "There is no home folder to keep threads in."))
}

pub(super) fn one(app: &App, id: &str) -> Result<Arc<Open>, ApiError> {
    threads(app)?.get(id).ok_or_else(|| fail(StatusCode::NOT_FOUND, "There is no such thread."))
}

pub(super) fn no(err: anyhow::Error) -> ApiError {
    let text = format!("{err:#}");
    let mut chars = text.chars();
    let first = chars.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    fail(StatusCode::CONFLICT, format!("{first}{}", chars.as_str()))
}

/// Outside the guard: the token is the thread's own and opens nothing else.
pub async fn mcp(State(app): State<Arc<App>>, headers: HeaderMap, body: String) -> axum::response::Response {
    use axum::response::IntoResponse;
    let pass = headers.get(axum::http::header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or_default();
    let (Some(threads), Ok(message)) = (app.code.clone(), serde_json::from_str::<Value>(&body)) else { return StatusCode::BAD_REQUEST.into_response() };
    match threads.mcp(pass, &message).await {
        None => StatusCode::UNAUTHORIZED.into_response(),
        Some(None) => StatusCode::ACCEPTED.into_response(),
        Some(Some(answer)) => Json(answer).into_response(),
    }
}

/// Everything that waits for a password, a secret or a yes to one. `GET /api/admin`
pub async fn admin_asks(State(app): State<Arc<App>>) -> Reply {
    ok(json!({ "asks": threads(&app)?.admin.pending() }))
}

#[derive(Deserialize)]
pub struct AdminAnswer {
    yes: bool,
    #[serde(default)]
    password: Option<crate::admin::Secret>,
    #[serde(default)]
    value: Option<crate::admin::Secret>,
    #[serde(default)]
    keep_minutes: u8,
    #[serde(default)]
    always: bool,
}

/// Only the person's own app may answer: `required_scope` asks for `admin`.
pub async fn admin_answer(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<AdminAnswer>) -> Reply {
    use crate::admin::{AdminError, Answer, PendingKind, SecretAnswer};
    let admin = Arc::clone(&threads(&app)?.admin);
    let secret = admin.pending().iter().any(|p| p.id == id && p.kind == PendingKind::Secret);
    let done = if secret { admin.answer_secret(&id, SecretAnswer { yes: body.yes, value: body.value }) } else { admin.answer(&id, Answer { yes: body.yes, password: body.password, keep_minutes: body.keep_minutes, always: body.always }) };
    done.map_err(|err| match err {
        AdminError::NotFound => fail(StatusCode::GONE, "That question is no longer open."),
        err => fail(StatusCode::BAD_REQUEST, err.to_string()),
    })?;
    ok(json!({ "ok": true }))
}

/// Git and the disk may be slow; they do not hold up anybody else's request.
pub(super) async fn aside<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f).await.map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("It stopped: {err}")))?.map_err(no)
}

pub async fn overview(State(app): State<Arc<App>>) -> Reply {
    let threads = threads(&app)?;
    let here = app.project();
    aside(move || {
        let mut paths = threads.projects();
        if here.join(".git").exists() && !paths.contains(&here) {
            paths.push(here);
        }
        let projects: Vec<Value> = paths
            .iter()
            .filter(|p| p.is_dir())
            .map(|p| {
                json!({
                    "path": p,
                    "name": p.file_name().map(|n| n.to_string_lossy()),
                    "git": crate::git::has_head(p),
                    "branch": crate::git::current_branch(p),
                })
            })
            .collect();
        Ok(json!({ "projects": projects, "threads": threads.all() }))
    })
    .await
    .and_then(ok)
}

#[derive(Deserialize)]
pub struct Folder {
    path: PathBuf,
}

pub async fn add_project(State(app): State<Arc<App>>, Json(body): Json<Folder>) -> Reply {
    let path = threads(&app)?.add_project(&body.path).map_err(no)?;
    ok(json!({ "path": path }))
}

pub async fn drop_project(State(app): State<Arc<App>>, Query(body): Query<Folder>) -> Reply {
    threads(&app)?.drop_project(&body.path).map_err(no)?;
    ok(json!({ "ok": true }))
}

/// Only folders the person put here; asking about one is not a way to read the rest of the disk.
pub(super) fn known(app: &App, threads: &Threads, root: &PathBuf) -> Result<(), ApiError> {
    if threads.projects().contains(root) || *root == app.project() || threads.all().iter().any(|t| t["cwd"] == json!(root)) {
        return Ok(());
    }
    Err(fail(StatusCode::NOT_FOUND, "That folder is not one of your projects."))
}

#[derive(Deserialize)]
pub struct Engine {
    engine: String,
    root: PathBuf,
}

pub async fn engine(State(app): State<Arc<App>>, Query(query): Query<Engine>) -> Reply {
    let threads = threads(&app)?;
    known(&app, &threads, &query.root)?;
    ok(threads.catalog(&query.engine, &query.root).await.map_err(no)?)
}

#[derive(Deserialize)]
pub struct Find {
    root: PathBuf,
    #[serde(default)]
    q: String,
    #[serde(default)]
    about: Option<u8>,
}

pub async fn find(State(app): State<Arc<App>>, Query(query): Query<Find>) -> Reply {
    let threads = threads(&app)?;
    known(&app, &threads, &query.root)?;
    aside(move || {
        let began = std::time::Instant::now();
        let places = if query.about == Some(1) { threads.finder.locate(&query.root, &query.q, 10) } else { threads.finder.mention(&query.root, query.q.trim(), 14) };
        Ok(json!({ "places": places, "ms": began.elapsed().as_millis() as u64 }))
    })
    .await
    .and_then(ok)
}

#[derive(Deserialize)]
pub struct Words {
    #[serde(default)]
    q: String,
}

pub async fn search(State(app): State<Arc<App>>, Query(query): Query<Words>) -> Reply {
    let threads = threads(&app)?;
    aside(move || Ok(json!({ "found": threads.search(&query.q, 30) }))).await.and_then(ok)
}

pub async fn start(State(app): State<Arc<App>>, Json(mut body): Json<New>) -> Reply {
    let threads = threads(&app)?;
    // A new folder is added first, which only the person's own app may do.
    let folder = std::fs::canonicalize(&body.project).unwrap_or_else(|_| body.project.clone());
    if folder != app.project() && !threads.projects().contains(&folder) {
        return Err(fail(StatusCode::FORBIDDEN, "Add that folder to your projects first."));
    }
    let said = Said { text: body.text.clone(), files: std::mem::take(&mut body.files), ..Default::default() };
    let (me, strange) = (Arc::clone(&threads), body.pull.is_some());
    let open = aside(move || me.make(body)).await?;
    let id = open.view().id;
    // Setting up runs what the branch says, and a pull request may be a stranger's. The person starts that one.
    if open.view().branch.is_some() && !strange {
        super::code_run::set_up(&app, &open.view()).await;
    }
    threads.say(&id, said, false).map_err(no)?;
    tokio::spawn(async move { threads.name_it(&id).await });
    ok(json!({ "thread": open.shown() }))
}

#[derive(Deserialize)]
pub struct Arrange {
    to: usize,
    was: String,
}

pub async fn arrange(State(app): State<Arc<App>>, UrlPath((id, at)): UrlPath<(String, usize)>, Json(body): Json<Arrange>) -> Reply {
    threads(&app)?.arrange(&id, at, body.to, &body.was).map_err(no)?;
    ok(json!({ "ok": true }))
}

pub async fn change(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<Change>) -> Reply {
    let open = threads(&app)?.change(&id, body).map_err(no)?;
    ok(json!({ "thread": open.shown() }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Sure {
    sure: u8,
}

pub async fn delete(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Query(query): Query<Sure>) -> Reply {
    let threads = threads(&app)?;
    one(&app, &id)?;
    let gone = id.clone();
    aside(move || threads.delete(&id, query.sure == 1)).await?;
    app.terms.close_thread(&gone);
    app.look.close_thread(&gone);
    ok(json!({ "ok": true }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Before {
    before: Option<usize>,
    /// Only what is there from this entry on, with the thread as it is now.
    after: Option<usize>,
}

pub async fn log(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Query(query): Query<Before>) -> Reply {
    let open = one(&app, &id)?;
    let Some(first) = query.after else { return ok(open.page(query.before)) };
    let mut page = open.page_from(first);
    page["thread"] = open.shown();
    ok(page)
}

pub async fn entry(State(app): State<Arc<App>>, UrlPath((id, n)): UrlPath<(String, usize)>) -> Reply {
    one(&app, &id)?.entry(n).map(|e| json!({ "entry": e })).ok_or_else(|| fail(StatusCode::NOT_FOUND, "That is not there.")).and_then(ok)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Say {
    text: String,
    files: Vec<String>,
    now: bool,
}

pub async fn say(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<Say>) -> Reply {
    if body.text.trim().is_empty() && body.files.is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "There is nothing to send."));
    }
    let open = one(&app, &id)?;
    let (threads, said) = (threads(&app)?, Said { text: body.text, files: body.files, ..Default::default() });
    if body.now { threads.say_now(&id, said) } else { threads.say(&id, said, false) }.map_err(no)?;
    ok(json!({ "thread": open.shown() }))
}

pub async fn stop(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    threads(&app)?.stop(&id).map_err(no)?;
    ok(json!({ "ok": true }))
}

pub async fn compact(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    threads(&app)?.compact(&id).await.map_err(no)?;
    ok(json!({ "ok": true }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Rewind {
    turn: usize,
    files: bool,
    undo: bool,
}

pub async fn rewind(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<Rewind>) -> Reply {
    let threads = threads(&app)?;
    if body.undo {
        return ok(json!({ "kept": threads.unwind(&id).await.map_err(no)? }));
    }
    let (said, kept) = threads.rewind(&id, body.turn, body.files).await.map_err(no)?;
    ok(json!({ "said": said, "kept": kept }))
}

#[derive(Deserialize)]
pub struct Split {
    turn: usize,
}

pub async fn split(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<Split>) -> Reply {
    ok(json!({ "thread": threads(&app)?.split(&id, body.turn).await.map_err(no)?.shown() }))
}

#[derive(Deserialize)]
pub struct Later {
    on: bool,
}

pub async fn later(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<Later>) -> Reply {
    threads(&app)?.later(&id, body.on).map_err(no)?;
    ok(json!({ "ok": true }))
}

pub async fn answer(State(app): State<Arc<App>>, UrlPath((id, ask)): UrlPath<(String, String)>, Json(body): Json<Answer>) -> Reply {
    if !threads(&app)?.reply(&id, &ask, body).map_err(no)? {
        return Err(fail(StatusCode::GONE, "That question is no longer open."));
    }
    ok(json!({ "ok": true }))
}

pub async fn unqueue(State(app): State<Arc<App>>, UrlPath((id, at)): UrlPath<(String, usize)>) -> Reply {
    ok(json!({ "said": threads(&app)?.unqueue(&id, at).map_err(no)? }))
}

#[derive(Deserialize)]
pub struct Restore {
    turn: usize,
    #[serde(default)]
    undo: bool,
}

pub async fn restore(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<Restore>) -> Reply {
    let threads = threads(&app)?;
    let kept = aside(move || threads.restore(&id, body.turn, body.undo)).await?;
    ok(json!({ "kept": kept }))
}

pub async fn git(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let thread = one(&app, &id)?.view();
    aside(move || Ok(crate::code_threads::status(&thread))).await.and_then(ok)
}

pub async fn commit(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<Commit>) -> Reply {
    let (threads, thread) = (threads(&app)?, one(&app, &id)?.view());
    let commit = aside(move || threads.quietly(&thread, false, || crate::code_threads::commit(&thread, &body))).await?;
    ok(json!({ "commit": commit }))
}

pub async fn merge(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let (threads, thread) = (threads(&app)?, one(&app, &id)?.view());
    aside(move || threads.quietly(&thread, true, || crate::code_threads::merge(&thread))).await?;
    ok(json!({ "ok": true }))
}

pub async fn update(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let threads = threads(&app)?;
    one(&app, &id)?;
    let clean = aside(move || threads.take_base(&id)).await?;
    ok(json!({ "clean": clean }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Pull {
    title: String,
    body: String,
    draft: bool,
}

pub async fn pull_request(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<Pull>) -> Reply {
    let threads = threads(&app)?;
    let url = aside(move || threads.pull_request(&id, &body.title, &body.body, body.draft)).await?;
    ok(json!({ "url": url }))
}

#[derive(Deserialize)]
pub struct Attach {
    name: String,
    data: String,
}

pub async fn attach(State(app): State<Arc<App>>, Json(body): Json<Attach>) -> Reply {
    let threads = threads(&app)?;
    aside(move || {
        let bytes = crate::attachments::decode_base64(&body.data)?;
        anyhow::ensure!(bytes.len() <= ATTACH, "that file is larger than 12 MB");
        Ok(json!({ "path": threads.attach(&body.name, &bytes)? }))
    })
    .await
    .and_then(ok)
}

#[derive(Deserialize)]
pub struct Attached {
    path: PathBuf,
}

type Shown = anyhow::Result<(&'static str, Vec<u8>)>;

async fn shown(f: impl FnOnce() -> Shown + Send + 'static) -> axum::response::Response {
    use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
    use axum::response::IntoResponse;
    match aside(f).await {
        Ok((kind, bytes)) => ([(CONTENT_TYPE, kind), (CACHE_CONTROL, "no-store")], bytes).into_response(),
        Err(err) => err.into_response(),
    }
}

/// A picture somebody attached to a message, and nothing else of this computer.
pub async fn attached(State(app): State<Arc<App>>, Query(ask): Query<Attached>) -> axum::response::Response {
    match threads(&app) {
        Ok(threads) => shown(move || threads.picture(&ask.path)).await,
        Err(err) => axum::response::IntoResponse::into_response(err),
    }
}

#[derive(Deserialize)]
pub struct Within {
    #[serde(default)]
    path: String,
}

pub async fn tree(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Query(at): Query<Within>) -> Reply {
    let thread = one(&app, &id)?.view();
    ok(json!(aside(move || files::list(&thread.cwd, &at.path)).await?))
}

pub async fn file(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Query(at): Query<Within>) -> Reply {
    let thread = one(&app, &id)?.view();
    ok(json!(aside(move || files::read(&thread.cwd, &at.path)).await?))
}

pub async fn picture(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Query(at): Query<Within>) -> axum::response::Response {
    match one(&app, &id) {
        Ok(open) => shown(move || files::picture(&open.view().cwd, &at.path)).await,
        Err(err) => axum::response::IntoResponse::into_response(err),
    }
}

#[derive(Deserialize)]
pub struct Written {
    path: String,
    text: String,
    /// What `file` said about it when it was read.
    was: String,
}

pub async fn save_file(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<Written>) -> Reply {
    let (threads, thread) = (threads(&app)?, one(&app, &id)?.view());
    ok(json!({ "mark": aside(move || threads.save_file(&thread, &body.path, &body.text, &body.was)).await? }))
}

type Many = std::pin::Pin<Box<dyn Stream<Item = Result<SseEvent, Infallible>> + Send>>;
type Frames = Sse<axum::response::sse::KeepAliveStream<Many>>;

fn sent(frames: Many) -> Frames {
    Sse::new(frames).keep_alive(KeepAlive::default())
}

/// `first`, then every frame. A viewer that fell behind gets `again` and carries on.
fn frames(first: String, rx: broadcast::Receiver<Arc<str>>, again: impl Fn() -> (String, broadcast::Receiver<Arc<str>>) + Send + 'static) -> Many {
    Box::pin(stream::unfold((Some(first), rx, again), |(first, mut rx, again)| async move {
        if let Some(first) = first {
            return Some((Ok(SseEvent::default().data(first)), (None, rx, again)));
        }
        match rx.recv().await {
            Ok(frame) => Some((Ok(SseEvent::default().data(&*frame)), (None, rx, again))),
            Err(RecvError::Lagged(_)) => {
                let (page, rx) = again();
                Some((Ok(SseEvent::default().data(page)), (None, rx, again)))
            }
            Err(RecvError::Closed) => None,
        }
    }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Token {
    token: Option<String>,
    /// Also what changes in the other threads, so that a screen with the list needs one connection and not two.
    list: u8,
}

/// The log of a thread leaves the memory with the last screen that shows it.
struct Viewer(Arc<Open>);

impl Drop for Viewer {
    fn drop(&mut self) {
        self.0.rest();
    }
}

pub async fn stream(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Query(query): Query<Token>, headers: HeaderMap) -> Result<Frames, ApiError> {
    app.identify_any(&headers, query.token.as_deref()).ok_or_else(|| fail(StatusCode::UNAUTHORIZED, "a token is required"))?;
    let open = one(&app, &id)?;
    let threads = threads(&app)?;
    let rx = threads.watch();
    let all = json!({ "threads": threads.all() }).to_string();
    let others = frames(all, rx, move || {
        let rx = threads.watch();
        (json!({ "threads": threads.all() }).to_string(), rx)
    });
    let (page, rx) = open.watch();
    let open = Viewer(open);
    let this = frames(page, rx, move || open.0.watch());
    Ok(sent(if query.list == 1 { Box::pin(stream::select(others, this)) } else { this }))
}

pub async fn events(State(app): State<Arc<App>>, Query(query): Query<Token>, headers: HeaderMap) -> Result<Frames, ApiError> {
    app.identify_any(&headers, query.token.as_deref()).ok_or_else(|| fail(StatusCode::UNAUTHORIZED, "a token is required"))?;
    let threads = threads(&app)?;
    let rx = threads.watch();
    let all = json!({ "threads": threads.all() }).to_string();
    Ok(sent(frames(all, rx, move || {
        let rx = threads.watch();
        (json!({ "threads": threads.all() }).to_string(), rx)
    })))
}
