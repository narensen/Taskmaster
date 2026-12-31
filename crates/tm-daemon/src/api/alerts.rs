//! Phone notifications: Web Push subscriptions, ntfy, and alerts when a run needs a person.
//!
//! ```text
//! GET  /api/push                  VAPID public key, subscriptions, and ntfy configuration
//! POST /api/push/subscribe        {endpoint, p256dh, auth, label?} save a browser subscription
//! POST /api/push/unsubscribe      {endpoint} forget a browser subscription
//! POST /api/push/ntfy             {on, server?} turn ntfy on with a private topic, or off
//! POST /api/push/test             send one test notification to every configured channel
//! ```

use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ApiError, App, Reply, fail, ok};
use crate::push::{Note, Push, Subscription};

fn push_of(app: &App) -> Result<Arc<Push>, ApiError> {
    app.push
        .clone()
        .ok_or_else(|| fail(StatusCode::SERVICE_UNAVAILABLE, "phone notifications are off on this daemon"))
}

fn view_json(push: Option<&Push>) -> Value {
    match push {
        Some(push) => {
            let mut view = push.view();
            view["enabled"] = json!(true);
            view
        }
        None => json!({
            "enabled": false,
            "public_key": "",
            "subscriptions": [],
            "ntfy": Value::Null,
        }),
    }
}

impl App {
    /// Forward every approval question raised by a run to configured phone notification channels.
    pub(super) fn spawn_alerts(self: &Arc<Self>) {
        if self.push.is_none() {
            return;
        }
        self.watch_t3();
        let mut bots = self.computer_team.bot_alerts.subscribe();
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            use tokio::sync::broadcast::error::RecvError;
            loop {
                match bots.recv().await {
                    Ok(note) => {
                        let Some(app) = weak.upgrade() else { return };
                        app.send_completion(note);
                    }
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => return,
                }
            }
        });
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(String, Value)>();
        self.register_alerts_tx(tx);
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            while let Some((run_id, question)) = rx.recv().await {
                let Some(app) = weak.upgrade() else { return };
                let Some(push) = app.push.clone() else { continue };
                let tool = question["tool"].as_str().unwrap_or("tool").trim();
                let reason = question["reason"].as_str().unwrap_or("").trim();
                let body = if reason.is_empty() {
                    format!("Needs approval for {tool}.")
                } else {
                    let short: String = reason.chars().take(140).collect();
                    format!("Needs approval for {tool}: {short}")
                };
                let note = Note {
                    title: format!("Taskmaster · {run_id}"),
                    body,
                    path: format!("/runs/{run_id}"),
                    tag: format!("run-{run_id}"),
                };
                // On the person's own phone the words can say which run and what for.
                let own = Note { title: format!("A coding run wants to use {tool}"), body: if reason.is_empty() { "It waits for your OK.".into() } else { reason.into() }, ..note.clone() };
                onto_feed(&own, "needs", app.run_about(&run_id));
                let base = super::connect::phone_base(&app).await;
                let sent = push.send(&note, &base).await;
                for err in sent.errors {
                    crate::log::note(&format!("phone notification failed: {err}"));
                }
            }
        });
    }
}

/// `GET /api/push`: VAPID public key, saved browser subscriptions, and ntfy topic.
pub(super) async fn push_view(State(app): State<Arc<App>>) -> Reply {
    ok(view_json(app.push.as_deref()))
}

#[derive(Deserialize)]
pub(super) struct SubscribeBody {
    endpoint: String,
    p256dh: String,
    auth: String,
    #[serde(default)]
    label: String,
}

/// `POST /api/push/subscribe`: save a browser's Web Push subscription.
pub(super) async fn subscribe(State(app): State<Arc<App>>, Json(body): Json<SubscribeBody>) -> Reply {
    let push = push_of(&app)?;
    push.subscribe(Subscription {
        endpoint: body.endpoint,
        p256dh: body.p256dh,
        auth: body.auth,
        label: body.label,
        added: String::new(),
    })
    .map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
    ok(view_json(Some(&push)))
}

#[derive(Deserialize)]
pub(super) struct UnsubscribeBody {
    endpoint: String,
}

/// `POST /api/push/unsubscribe`: remove a saved Web Push subscription.
pub(super) async fn unsubscribe(State(app): State<Arc<App>>, Json(body): Json<UnsubscribeBody>) -> Reply {
    let push = push_of(&app)?;
    let removed = push
        .unsubscribe(&body.endpoint)
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    let mut view = view_json(Some(&push));
    view["removed"] = json!(removed);
    ok(view)
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct NtfyBody {
    on: bool,
    server: Option<String>,
}

/// `POST /api/push/ntfy`: enable ntfy with a freshly generated private topic, or disable it.
pub(super) async fn set_ntfy(State(app): State<Arc<App>>, Json(body): Json<NtfyBody>) -> Reply {
    let push = push_of(&app)?;
    push.set_ntfy(body.on, body.server.as_deref())
        .map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
    ok(view_json(Some(&push)))
}

/// `POST /api/push/test`: send one test notification to every configured channel.
pub(super) async fn test(State(app): State<Arc<App>>) -> Reply {
    let push = push_of(&app)?;
    let base = super::connect::phone_base(&app).await;
    let note = Note {
        title: "Taskmaster".into(),
        body: "Notifications from this daemon reach this device.".into(),
        path: "/connect".into(),
        tag: "taskmaster-test".into(),
    };
    let sent = push.send(&note, &base).await;
    ok(json!(sent))
}

#[derive(Deserialize)]
pub(super) struct NotesQuery {
    #[serde(default)]
    after: u64,
    #[serde(default)]
    wait: u64,
    /// "on" or "off", from an app that can ring.
    calls: Option<String>,
    /// What became of the calls this phone was asked to ring for.
    rang: Option<String>,
}

/// `GET /api/phone/notes`: held open until something happens.
pub(super) async fn phone_notes(State(app): State<Arc<App>>, Query(q): Query<NotesQuery>) -> Reply {
    let feed = crate::phone_notes::feed();
    if let Some(calls) = &q.calls {
        feed.takes_calls(calls == "on");
    }
    if let Some(rang) = &q.rang {
        feed.heard_back(rang);
    }
    let (last, notes) = feed.after(q.after, std::time::Duration::from_secs(q.wait)).await;
    // Work goes on, so a phone does well to hold the line. Otherwise it saves its battery and asks now and then.
    let busy = feed.coding.load(std::sync::atomic::Ordering::Relaxed)
        || feed.threads.load(std::sync::atomic::Ordering::Relaxed) > 0
        || app.computer_team.list().iter().any(|s| s.status == "running");
    ok(json!({ "last": last, "notes": notes, "busy": busy }))
}

/// Everything but a bot's own job, which goes to the feed with its real words.
fn onto_feed(note: &Note, kind: &str, about: String) {
    if !note.tag.starts_with("bot-") {
        crate::phone_notes::feed().push(crate::phone_notes::PhoneNote {
            kind: kind.into(),
            title: note.title.clone(),
            body: note.body.clone(),
            path: note.path.clone(),
            tag: note.tag.clone(),
            about,
            ..Default::default()
        });
    }
}

/// The phone relay returns only the public key, never another device's credentials.
pub(crate) async fn phone(State(app): State<Arc<App>>, Json(body): Json<Value>) -> Reply {
    let push = push_of(&app)?;
    let bad = |err: anyhow::Error| fail(StatusCode::BAD_REQUEST, err.to_string());
    match body["action"].as_str() {
        Some("key") => return ok(json!({"key": push.public_key()})),
        Some("native") => push.native(body["token"].as_str().unwrap_or_default(), body["enabled"].as_bool().unwrap_or(true)).map_err(bad)?,
        Some("web") => {
            let sub: Subscription = serde_json::from_value(body["subscription"].clone())
                .map_err(|_| fail(StatusCode::BAD_REQUEST, "Invalid browser subscription"))?;
            let host = sub.endpoint.strip_prefix("https://").and_then(|s| s.split_once('/')).map(|p| p.0).unwrap_or_default();
            if !matches!(host, "fcm.googleapis.com" | "updates.push.services.mozilla.com" | "web.push.apple.com")
                && !host.ends_with(".push.apple.com") {
                return Err(fail(StatusCode::BAD_REQUEST, "Unsupported push service"));
            }
            if body["enabled"] == false {
                push.unsubscribe(&sub.endpoint).map_err(bad)?;
            } else {
                push.subscribe(sub).map_err(bad)?;
            }
        }
        _ => return Err(fail(StatusCode::BAD_REQUEST, "Unknown notification action")),
    }
    ok(json!({"saved": true}))
}

impl App {
    /// What a coding run was asked for, in a few words.
    fn run_about(&self, id: &str) -> String {
        self.records().request(id).ok().flatten().and_then(|r| r.prompt).map(|p| crate::notify::clean_task_title(&p)).unwrap_or_default()
    }

    pub(super) fn send_completion(self: &Arc<Self>, note: Note) {
        let run = note.path.strip_prefix("/runs/").map(|id| self.run_about(id)).unwrap_or_default();
        onto_feed(&note, "done", run);
        self.push_out(note);
    }

    /// The paired phone reads what the thread said last. A push service only gets its title.
    fn thread_ended(self: &Arc<Self>, note: Note, said: Option<String>) {
        match said.filter(|s| !s.trim().is_empty()) {
            Some(said) => onto_feed(&Note { body: said, ..note.clone() }, "done", note.body.clone()),
            None => onto_feed(&note, "done", String::new()),
        }
        self.push_out(note);
    }

    fn push_out(self: &Arc<Self>, note: Note) {
        let Some(push) = self.push.clone().filter(|p| p.has_targets()) else { return };
        let app = self.clone();
        tokio::spawn(async move {
            let base = super::connect::phone_base(&app).await;
            for err in push.send(&note, &base).await.errors {
                crate::log::note(&format!("phone notification failed: {err}"));
            }
        });
    }

    fn watch_t3(self: &Arc<Self>) {
        if self.push.is_none() {
            return;
        }
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut previous = None;
            loop {
                let has_targets = {
                    let Some(app) = weak.upgrade() else { return };
                    // 4 snapshots/min × 50 threads when push targets exist; 1 check/min when idle.
                    let active = crate::phone_notes::feed().followed() || app.push.as_ref().is_some_and(|p| p.has_targets());
                    if !active {
                        previous = None;
                        crate::phone_notes::feed().coding.store(false, std::sync::atomic::Ordering::Relaxed);
                    } else if let Ok(Ok(snapshot)) = tokio::task::spawn_blocking(|| crate::t3_code::list_threads(None, None, 50, None)).await {
                        let coding = snapshot["threads"].as_array().is_some_and(|t| t.iter().any(|r| r["status"] == "running"));
                        crate::phone_notes::feed().coding.store(coding, std::sync::atomic::Ordering::Relaxed);
                        for note in completions(&mut previous, &snapshot) {
                            // One look per thread that has just ended.
                            let id = note.tag.trim_start_matches("t3-").to_string();
                            let said = tokio::task::spawn_blocking(move || crate::t3_code::last_words(&id)).await.ok().flatten();
                            app.thread_ended(note, said);
                        }
                    }
                    active
                };
                let secs = if has_targets { 15 } else { 60 };
                tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
            }
        });
    }
}

type Snapshot = std::collections::HashMap<String, (String, bool)>;

fn completions(previous: &mut Option<Snapshot>, snapshot: &Value) -> Vec<Note> {
    let mut notes = Vec::new();
    let mut next = Snapshot::new();
    for row in snapshot["threads"].as_array().into_iter().flatten() {
        let Some(id) = row["id"].as_str() else { continue };
        let run = row["run_id"].as_str().unwrap_or_default();
        let status = row["status"].as_str().unwrap_or_default();
        let done = matches!(status, "completed" | "failed");
        if done && previous.as_ref().is_some_and(|old| match old.get(id) {
            Some((last, finished)) => !finished || (!run.is_empty() && last != run),
            None => true,
        }) {
            let title: String = row["title"].as_str().unwrap_or("Run").chars().take(100).collect();
            notes.push(Note {
                title: if status == "failed" { "T3 Code couldn’t finish".into() } else { "T3 Code is done".into() },
                body: title,
                path: "/".into(),
                tag: format!("t3-{id}"),
            });
        }
        next.insert(id.to_owned(), (run.to_owned(), done));
    }
    *previous = Some(next);
    notes
}

#[test]
fn t3_completion_is_once_per_run() {
    let mut previous = None;
    let snapshot = |run: &str, status: &str| json!({"threads":[{"id":"thread","title":"Fix login","run_id":run,"status":status}]});
    assert!(completions(&mut previous, &snapshot("a","completed")).is_empty());
    assert!(completions(&mut previous, &snapshot("b","running")).is_empty());
    let notes = completions(&mut previous, &snapshot("b","completed"));
    assert_eq!(notes[0].title, "T3 Code is done");
    assert!(completions(&mut previous, &snapshot("b","completed")).is_empty());
    assert_eq!(completions(&mut previous, &snapshot("c","failed"))[0].body, "Fix login");
}
