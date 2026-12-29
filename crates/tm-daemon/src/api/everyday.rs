//! What a person needs around their bots: what they did and the way back, the first job, showing
//! something once, and giving a bot to a friend.
//!
//! ```text
//! GET  /api/computer/activity?before=&bot=   what the bots did, newest first
//! GET  /api/computer/activity/{id}           the files one of them touched
//! POST /api/computer/activity/{id}/undo      put them back, all or `change`
//! GET  /api/computer/first                   nothing done here yet, and a folder that could be sorted
//! POST /api/computer/first/sort              sort it: `folder`, `groups`
//! POST /api/setup/local-model                fetch a small model with Ollama; GET says how far it is
//! GET  /api/computer/demo                    what is seen while a person shows something
//! POST /api/computer/demo/{start|note|finish|cancel}
//! GET  /api/computer/recipes?bot=            what the bots were shown; POST saves one
//! POST /api/computer/recipes/{id}/run        do it again; DELETE /api/computer/recipes/{id}
//! GET  /api/bots/{id}/share                  a bot as a link, and what in it reads like personal details
//! POST /api/bots/import                      look at a link (`add: false`) or add its bot
//! POST /api/extension/seen                   Chrome tells what was pressed while something is shown
//! ```

use std::sync::{Arc, Mutex, OnceLock};

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{App, ApiError, Reply, fail, ok};
use crate::bot_share::Shared;
use crate::bots::BotStore;
use crate::file_changes::{Records, What};
use crate::recipes::{self, Book, Recipe, Seen};

fn bad(err: anyhow::Error) -> ApiError {
    fail(StatusCode::BAD_REQUEST, format!("{err:#}"))
}

fn records() -> Result<Records, ApiError> {
    Records::global().ok_or_else(|| fail(StatusCode::SERVICE_UNAVAILABLE, "There is no home folder to keep records in."))
}

/// Work with the disk or a helper, off the server's own threads.
pub(super) async fn aside<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f).await.map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("It stopped: {err}")))
}

// ---------------------------------------------------------------- what they did

const PAGE: usize = 40;

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct ActivityQuery {
    before: Option<u64>,
    bot: Option<String>,
}

pub(super) async fn activity(State(app): State<Arc<App>>, Query(q): Query<ActivityQuery>) -> Reply {
    let bot = q.bot.filter(|b| !b.is_empty());
    let before = q.before.unwrap_or(u64::MAX);
    let mut jobs: Vec<(u64, String, Value)> = app
        .computer_team
        .list()
        .into_iter()
        .filter(|s| s.created_at < before && bot.as_ref().is_none_or(|b| *b == s.bot_id))
        .map(|s| {
            let view = json!({
                "id": s.id, "kind": "job", "bot_id": s.bot_id, "bot_name": s.bot_name, "title": s.title.unwrap_or(s.task), "status": s.status,
                "origin": s.origin, "at": s.created_at, "finished_at": s.finished_at, "error": s.error,
                "checked": s.verification.map(|v| v.checked).unwrap_or_default(), "steps": s.step_count,
            });
            (s.created_at, s.id, view)
        })
        .collect();
    let Ok(records) = records() else { return ok(json!({ "jobs": [], "more": false })) };
    // One small file for each job shown, forty at most.
    let (jobs, more) = aside(move || {
        if bot.is_none() {
            jobs.extend(records.own().into_iter().filter(|o| o.at < before).map(|o| {
                let view = json!({ "id": o.id, "kind": "own", "title": o.title, "status": "done", "origin": "user", "at": o.at, "finished_at": o.at, "checked": [], "steps": 0 });
                (o.at, o.id, view)
            }));
        }
        jobs.sort_by(|a, b| b.0.cmp(&a.0));
        let more = jobs.len() > PAGE;
        jobs.truncate(PAGE);
        let jobs: Vec<Value> = jobs
            .into_iter()
            .map(|(_, id, mut view)| {
                view["files"] = json!(records.count(&id));
                view
            })
            .collect();
        (jobs, more)
    })
    .await?;
    ok(json!({ "jobs": jobs, "more": more }))
}

pub(super) async fn activity_one(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let session = app.computer_team.get(&id);
    let records = records()?;
    let at = id.clone();
    let files = aside(move || records.list(&at)).await?;
    // Commands and clicks leave no record of what they changed, so they are said, not hidden.
    let steps = session.as_ref().map(|s| s.steps.as_slice()).unwrap_or_default();
    let commands: Vec<&str> = steps.iter().filter(|s| s.ok && s.tool.ends_with("use_terminal")).map(|s| s.summary.as_str()).take(30).collect();
    let home = crate::settings::home_dir();
    let place = |p: &std::path::Path| home.as_ref().and_then(|h| p.strip_prefix(h).ok()).unwrap_or(p).display().to_string();
    let files: Vec<Value> = files
        .iter()
        .filter(|c| c.what != What::Folder)
        .map(|c| json!({ "id": c.id, "what": c.what, "path": place(&c.path), "from": c.from.as_deref().map(place), "stuck": c.stuck, "undone": c.undone, "at": c.at }))
        .collect();
    ok(json!({ "id": id, "files": files, "commands": commands, "reply": session.map(|s| s.final_reply) }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct UndoBody {
    change: Option<String>,
}

pub(super) async fn undo(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<UndoBody>) -> Reply {
    if app.computer_team.get(&id).is_some_and(|s| matches!(s.status.as_str(), "running" | "needs_human")) {
        return Err(fail(StatusCode::CONFLICT, "The bot is still working on this. Stop it first."));
    }
    let records = records()?;
    let told = aside(move || (records.undo(&id, body.change.as_deref()), records.count(&id))).await?;
    ok(json!({ "back": told.0.back, "left": told.0.left, "files": told.1 }))
}

// ---------------------------------------------------------------- the first job

/// Fewer files than this are not worth a first impression.
const WORTH_SORTING: usize = 8;

fn folder(name: &str) -> Option<std::path::PathBuf> {
    ["Downloads", "Desktop", "Documents"].contains(&name).then(|| crate::settings::home_dir().map(|h| h.join(name))).flatten()
}

pub(super) async fn first(State(app): State<Arc<App>>) -> Reply {
    let fresh = app.computer_team.list().is_empty();
    let plan = aside(|| {
        ["Downloads", "Desktop"].into_iter().find_map(|name| {
            let plan = crate::tidy::plan(&folder(name)?).ok().filter(|p| p.count >= WORTH_SORTING)?;
            Some(json!({ "folder": name, "count": plan.count, "groups": plan.groups }))
        })
    })
    .await?;
    ok(json!({ "fresh": fresh, "plan": plan }))
}

#[derive(Deserialize)]
pub(super) struct SortBody {
    folder: String,
    groups: Vec<String>,
}

pub(super) async fn sort(Json(body): Json<SortBody>) -> Reply {
    let dir = folder(&body.folder).ok_or_else(|| fail(StatusCode::BAD_REQUEST, "This folder cannot be sorted from here."))?;
    let records = records()?;
    let (own, moved) = aside(move || crate::tidy::sort(&records, &dir, &body.groups)).await?.map_err(bad)?;
    ok(json!({ "id": own.id, "moved": moved }))
}

#[derive(Default, Clone, serde::Serialize)]
pub(super) struct Fetching {
    pub(super) model: String,
    done: u64,
    total: u64,
    /// "" | "fetching" | "ready" | "failed"
    state: &'static str,
    error: String,
}

pub(super) fn fetching() -> &'static Mutex<Fetching> {
    static SLOT: OnceLock<Mutex<Fetching>> = OnceLock::new();
    SLOT.get_or_init(Mutex::default)
}

fn ollama() -> String {
    std::env::var("TM_OLLAMA_URL").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| "http://127.0.0.1:11434".into()).trim_end_matches('/').to_string()
}

/// Small enough for this computer, and able to use tools.
fn model_for_this_computer() -> &'static str {
    let kb = std::fs::read_to_string("/proc/meminfo").ok().and_then(|t| t.lines().next()?.split_whitespace().nth(1)?.parse::<u64>().ok());
    if kb.is_some_and(|kb| kb < 11_000_000) { "qwen3:1.7b" } else { "qwen3:4b" }
}

pub(super) async fn local_model() -> Reply {
    let (running, models) = aside(|| {
        let got = ureq::get(&format!("{}/api/tags", ollama())).timeout(std::time::Duration::from_secs(2)).call().ok().and_then(|r| r.into_json::<Value>().ok());
        let names: Vec<String> = got.iter().flat_map(|v| v["models"].as_array().into_iter().flatten()).filter_map(|m| m["name"].as_str().map(str::to_string)).collect();
        (got.is_some(), names)
    })
    .await?;
    ok(json!({ "running": running, "models": models, "suggested": model_for_this_computer(), "fetching": *fetching().lock().unwrap() }))
}

pub(super) async fn fetch_local_model() -> Reply {
    fetch(model_for_this_computer())
}

/// One download at a time. A second request gets the state of the first.
pub(super) fn fetch(model: &'static str) -> Reply {
    {
        let mut slot = fetching().lock().unwrap();
        if slot.state == "fetching" {
            return ok(json!({ "fetching": *slot }));
        }
        *slot = Fetching { model: model.into(), state: "fetching", ..Default::default() };
    }
    std::thread::spawn(move || {
        let end = pull(model);
        let mut slot = fetching().lock().unwrap();
        match end {
            Ok(()) => slot.state = "ready",
            Err(err) => (slot.state, slot.error) = ("failed", format!("{err:#}")),
        }
    });
    ok(json!({ "fetching": *fetching().lock().unwrap() }))
}

fn pull(model: &str) -> anyhow::Result<()> {
    use std::io::BufRead as _;
    let answer = ureq::post(&format!("{}/api/pull", ollama())).send_json(json!({ "model": model })).map_err(|_| anyhow::anyhow!("Ollama did not answer. Is it running?"))?;
    for line in std::io::BufReader::new(answer.into_reader()).lines() {
        let said: Value = serde_json::from_str(&line?)?;
        if let Some(err) = said["error"].as_str() {
            anyhow::bail!("{err}");
        }
        if said["status"] == "success" {
            return Ok(());
        }
        if let Some(total) = said["total"].as_u64() {
            let mut slot = fetching().lock().unwrap();
            // Several parts come one after another. The biggest is the model itself.
            if total >= slot.total {
                (slot.total, slot.done) = (total, said["completed"].as_u64().unwrap_or(0));
            }
        }
    }
    anyhow::bail!("The download stopped early. Try again: it goes on where it was.")
}

// ---------------------------------------------------------------- show it once

pub(super) async fn demo() -> Reply {
    ok(json!({ "watching": aside(recipes::watching).await? }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct DemoBody {
    bot_id: String,
    text: String,
}

fn tell_browser(on: bool) {
    let hub = crate::chrome_extension::ChromeExtensionHub::global();
    if hub.is_ready() {
        tokio::spawn(async move {
            let _ = hub.call(if on { "record.start" } else { "record.stop" }, json!({}), Some(4000)).await;
        });
    }
}

pub(super) async fn demo_step(State(app): State<Arc<App>>, UrlPath(step): UrlPath<String>, Json(body): Json<DemoBody>) -> Reply {
    match step.as_str() {
        "start" => {
            let bot = BotStore::global().resolve_or_default(Some(&body.bot_id));
            if crate::desktop_overlay::is_running() {
                return Err(fail(StatusCode::CONFLICT, "A bot is using your screen right now. Show it when that is done."));
            }
            let id = bot.id.clone();
            let watching = aside(move || recipes::start(&id)).await?.map_err(bad)?;
            tell_browser(true);
            let look = crate::desktop_overlay::Who::of(&bot);
            let _ = aside(move || {
                crate::desktop_overlay::start(look, |event| {
                    use crate::desktop_overlay::OverlayEvent as E;
                    match event {
                        // The window takes it from here, so the person can read what was seen.
                        E::Stop | E::Done => {
                            recipes::pause();
                            crate::desktop_overlay::stop();
                        }
                        E::Steer(text) => {
                            recipes::note(Seen { kind: "note".into(), text, ..Default::default() });
                        }
                        E::MediaKey(_) => {}
                    }
                });
                crate::desktop_overlay::set_state("watching", "");
                crate::desktop_overlay::set_next_act_step("Watching", "Go ahead, show me how", None);
            })
            .await;
            ok(json!({ "watching": watching }))
        }
        "note" => ok(json!({ "ok": recipes::note(Seen { kind: "note".into(), text: body.text, ..Default::default() }) })),
        "cancel" => {
            end_demo().await?;
            ok(json!({ "ok": true }))
        }
        "finish" => {
            let (bot_id, seen) = end_demo().await?.ok_or_else(|| fail(StatusCode::CONFLICT, "Nothing is being shown."))?;
            if seen.is_empty() {
                return Err(fail(StatusCode::UNPROCESSABLE_ENTITY, "Nothing was seen. Some apps tell nothing about themselves. Write a note while you show it, or do it in Chrome with the Taskmaster extension."));
            }
            let mut made = write_down(&app, &bot_id, &seen).await;
            let by_model = made.is_some();
            let mut recipe = made.take().unwrap_or_else(|| recipes::plain(&seen));
            recipe.bot_id = bot_id;
            ok(json!({ "recipe": recipe, "seen": seen.iter().map(Seen::line).collect::<Vec<_>>(), "by_model": by_model }))
        }
        _ => Err(fail(StatusCode::NOT_FOUND, "There is no such step.")),
    }
}

async fn end_demo() -> Result<Option<(String, Vec<Seen>)>, ApiError> {
    tell_browser(false);
    aside(|| {
        let was = recipes::finish();
        if was.is_some() {
            crate::desktop_overlay::stop();
        }
        was
    })
    .await
}

/// One small call to the bot's own engine. Nothing comes back when it cannot, or takes too long.
async fn write_down(app: &Arc<App>, bot_id: &str, seen: &[Seen]) -> Option<Recipe> {
    let bot = BotStore::global().resolve_or_default(Some(bot_id));
    let id = crate::computer_team::resolve_default_harness(&app.project(), (!bot.harness.is_empty()).then_some(bot.harness.as_str()));
    let model = crate::computer_team::resolve_default_model((!bot.model.is_empty()).then_some(bot.model.as_str()));
    let harness = tm_harness::harness(&crate::usage::canonical_provider(&id)).ok()?;
    let scratch = std::env::temp_dir().join(format!("tm-shown-{}", crate::secret::random_hex(4).ok()?));
    std::fs::create_dir_all(&scratch).ok()?;
    let call = crate::suggest::small_call(harness, model, &scratch, recipes::prompt(seen), "show-once");
    let said = tokio::time::timeout(std::time::Duration::from_secs(75), call).await;
    let _ = std::fs::remove_dir_all(&scratch);
    recipes::read_reply(&said.ok()?.0?, seen)
}

pub(super) async fn seen_in_chrome(headers: HeaderMap, Json(body): Json<Seen>) -> Reply {
    super::extension::check_origin(&headers)?;
    ok(json!({ "ok": recipes::note(body) }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct BotQuery {
    bot: Option<String>,
}

pub(super) async fn list_recipes(Query(q): Query<BotQuery>) -> Reply {
    ok(json!({ "recipes": Book::global().list(q.bot.as_deref()) }))
}

pub(super) async fn save_recipe(Json(body): Json<Recipe>) -> Reply {
    ok(json!({ "recipe": Book::global().save(body).map_err(bad)? }))
}

pub(super) async fn remove_recipe(UrlPath(id): UrlPath<String>) -> Reply {
    Book::global().remove(&id).map_err(bad)?;
    ok(json!({ "ok": true }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct RunBody {
    inputs: Map<String, Value>,
}

pub(super) async fn run_recipe(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<RunBody>) -> Reply {
    let recipe = Book::global().get(&id).ok_or_else(|| fail(StatusCode::NOT_FOUND, "This one was removed."))?;
    let start = serde_json::from_value(json!({ "task": recipe.task(&body.inputs), "bot_id": recipe.bot_id })).map_err(|e| bad(e.into()))?;
    let reply = super::ops::start_computer_session(State(app), Json(start)).await?;
    Book::global().ran(&id);
    Ok(reply)
}

// ---------------------------------------------------------------- give a bot to a friend

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct ShareQuery {
    /// Leave out what it was shown.
    bare: bool,
}

pub(super) async fn share_bot(UrlPath(id): UrlPath<String>, Query(q): Query<ShareQuery>) -> Reply {
    let bot = BotStore::global().get(&id).ok_or_else(|| fail(StatusCode::NOT_FOUND, "There is no such bot."))?;
    let shown = if q.bare { Vec::new() } else { Book::global().list(Some(&id)) };
    let shared = Shared::of(&bot, &shown);
    ok(json!({ "link": shared.link().map_err(bad)?, "bot": shared, "personal": shared.personal() }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct ImportBody {
    link: String,
    add: bool,
}

pub(super) async fn import_bot(State(app): State<Arc<App>>, Json(body): Json<ImportBody>) -> Reply {
    let shared = Shared::read(&body.link).map_err(bad)?;
    if !body.add {
        return ok(json!({ "bot": shared }));
    }
    let (mut new, shown) = shared.into_bot();
    // Two bots with one name could not be told apart, and the friend's may well be called like one here.
    let taken: Vec<String> = BotStore::global().list().iter().map(|b| b.name.to_lowercase()).collect();
    if let Some(name) = new.name.clone() {
        new.name = std::iter::once(name.clone()).chain((2..100).map(|n| format!("{} {n}", name.chars().take(56).collect::<String>().trim_end()))).find(|n| !taken.contains(&n.to_lowercase()));
    }
    let bot = BotStore::global().upsert(new).map_err(bad)?;
    for recipe in shown {
        Book::global().save(Recipe { bot_id: bot.id.clone(), ..recipe }).map_err(bad)?;
    }
    super::ops::bump_bots_rev();
    app.supabase.wake_sync();
    ok(json!({ "bot": bot }))
}
