//! Desktop and webhook notifications for approvals, limits, and finished runs (Item 4.5).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxNotification {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    pub created_at: String,
    #[serde(default)]
    pub read: bool,
}

fn inbox_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

fn memory_inbox() -> &'static std::sync::Mutex<Vec<InboxNotification>> {
    static MEM: std::sync::OnceLock<std::sync::Mutex<Vec<InboxNotification>>> = std::sync::OnceLock::new();
    MEM.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

#[cfg(test)]
std::thread_local! {
    static TEST_INBOX_PATH: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn with_test_inbox_path<R>(override_path: Option<PathBuf>, f: impl FnOnce() -> R) -> R {
    struct Guard(Option<PathBuf>);
    impl Drop for Guard {
        fn drop(&mut self) {
            TEST_INBOX_PATH.with(|cell| *cell.borrow_mut() = self.0.take());
        }
    }
    let prev = TEST_INBOX_PATH.with(|cell| cell.replace(override_path));
    let _guard = Guard(prev);
    f()
}

fn inbox_path() -> Option<PathBuf> {
    #[cfg(test)]
    {
        TEST_INBOX_PATH.with(|cell| cell.borrow().clone())
    }
    #[cfg(not(test))]
    {
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join(".taskmaster").join("notifications-feed.json"))
    }
}

fn load_inbox_locked(path: Option<&Path>) -> Vec<InboxNotification> {
    if let Some(p) = path {
        crate::log::read_private(p)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    } else {
        memory_inbox().lock().unwrap().clone()
    }
}

fn save_inbox_locked(path: Option<&Path>, items: &[InboxNotification]) {
    if let Some(p) = path {
        let _ = crate::log::write_private_json(p, &items);
    } else {
        *memory_inbox().lock().unwrap() = items.to_vec();
    }
}

pub fn push_inbox(kind: &str, title: &str, detail: &str, route: Option<&str>) {
    let path = inbox_path();
    let _g = inbox_lock().lock().unwrap();
    let mut items = load_inbox_locked(path.as_deref());
    let id = format!(
        "ntf-{}",
        crate::secret::random_hex(4).unwrap_or_else(|_| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
                .to_string()
        })
    );
    items.insert(
        0,
        InboxNotification {
            id,
            kind: kind.to_string(),
            title: crate::redact::redact_with_runtime(title).into_owned(),
            detail: crate::redact::redact_with_runtime(detail).into_owned(),
            route: route.map(str::to_string),
            created_at: crate::time::rfc3339_now(),
            read: false,
        },
    );
    items.truncate(60);
    save_inbox_locked(path.as_deref(), &items);
}

pub fn list_inbox() -> Vec<InboxNotification> {
    let path = inbox_path();
    let _g = inbox_lock().lock().unwrap();
    load_inbox_locked(path.as_deref())
}

pub fn mark_inbox_read(id: Option<&str>) -> Vec<InboxNotification> {
    let path = inbox_path();
    let _g = inbox_lock().lock().unwrap();
    let mut items = load_inbox_locked(path.as_deref());
    for item in &mut items {
        if id.is_none_or(|target| target == item.id) {
            item.read = true;
        }
    }
    save_inbox_locked(path.as_deref(), &items);
    items
}

pub fn clear_inbox() {
    let path = inbox_path();
    let _g = inbox_lock().lock().unwrap();
    save_inbox_locked(path.as_deref(), &[]);
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationConfig {
    pub desktop: bool,
    /// Optional HTTPS webhook URL (localhost permitted in tests).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_url: Option<String>,
    pub on_approval: bool,
    pub on_limit: bool,
    pub on_finish: bool,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            desktop: false,
            webhook_url: None,
            on_approval: true,
            on_limit: true,
            on_finish: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyKind {
    ApprovalWaiting,
    LimitHit,
    RunFinished,
}

impl NotifyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApprovalWaiting => "approval_waiting",
            Self::LimitHit => "limit_hit",
            Self::RunFinished => "run_finished",
        }
    }
}

fn config_path(project: &Path) -> PathBuf {
    project.join(".taskmaster").join("notifications.json")
}

pub fn load(project: &Path) -> NotificationConfig {
    std::fs::read(config_path(project))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save(project: &Path, cfg: &NotificationConfig) -> anyhow::Result<()> {
    if let Some(ref url) = cfg.webhook_url {
        let u = url.trim();
        if !(u.is_empty()
            || u.starts_with("https://")
            || u.starts_with("http://127.0.0.1")
            || u.starts_with("http://localhost"))
        {
            anyhow::bail!("webhook_url must start with https://");
        }
    }
    let path = config_path(project);
    crate::log::write_private_json(&path, cfg)?;
    Ok(())
}

/// Dispatch desktop and/or webhook notification if enabled for `kind`.
pub async fn dispatch(
    cfg: &NotificationConfig,
    kind: NotifyKind,
    run_id: &str,
    title: &str,
    detail: &str,
) -> anyhow::Result<bool> {
    let enabled = match kind {
        NotifyKind::ApprovalWaiting => cfg.on_approval,
        NotifyKind::LimitHit => cfg.on_limit,
        NotifyKind::RunFinished => cfg.on_finish,
    };
    if !enabled {
        return Ok(false);
    }
    let mut sent = false;
    let route = if run_id.starts_with("comp-") {
        Some(format!("/computer?session={run_id}"))
    } else if !run_id.is_empty() && run_id != "test" {
        Some(format!("/runs/{run_id}"))
    } else {
        None
    };
    push_inbox(kind.as_str(), title, detail, route.as_deref());
    if cfg.desktop {
        send_desktop_os_only(title, detail);
        sent = true;
    }
    if let Some(url) = cfg.webhook_url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
        let payload = json!({
            "event": kind.as_str(),
            "run_id": run_id,
            "title": title,
            "detail": crate::secrets::redact_text(detail),
            "at": crate::time::rfc3339_now(),
        });
        let url = url.to_string();
        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(5)).build();
            agent.post(&url).send_json(payload).map_err(|err| match err {
                ureq::Error::Status(code, _) => anyhow::anyhow!("webhook returned HTTP {code}"),
                ureq::Error::Transport(t) => anyhow::anyhow!("webhook request failed: {t}"),
            })?;
            Ok(())
        })
        .await??;
        sent = true;
    }
    Ok(sent)
}

pub(crate) fn send_desktop(title: &str, detail: &str) {
    push_inbox("desktop", title, detail, Some("/computer"));
    if !cfg!(test) {
        send_desktop_os_only(title, detail);
    }
}

/// Record a single inbox notification and optionally deliver OS desktop / webhook alerts
/// without duplicating the inbox entry.
pub fn notify_once(
    project: Option<&Path>,
    kind: &str,
    title: &str,
    detail: &str,
    route: Option<&str>,
    send_desktop_os: bool,
) {
    push_inbox(kind, title, detail, route);
    if send_desktop_os && !cfg!(test) {
        send_desktop_os_only(title, detail);
    }
    if let Some(proj) = project {
        let cfg = load(proj);
        if let Some(url) = cfg.webhook_url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
            let payload = json!({
                "event": kind,
                "title": crate::redact::redact_with_runtime(title),
                "detail": crate::redact::redact_with_runtime(detail),
                "route": route,
                "at": crate::time::rfc3339_now(),
            });
            let url = url.to_string();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn_blocking(move || {
                    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(5)).build();
                    let _ = agent.post(&url).send_json(payload);
                });
            }
        }
    }
}

fn send_desktop_os_only(title: &str, detail: &str) {
    #[cfg(target_os = "linux")]
    {
        let _ = Command::new("notify-send")
            .args([title, detail])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "display notification {:?} with title {:?}",
            detail, title
        );
        let _ = Command::new("osascript")
            .args(["-e", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, routing::post};
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn webhook_receives_redacted_notification_payload() {
        let received: Arc<Mutex<Vec<serde_json::Value>>> = Arc::default();
        let slot = received.clone();
        let app = Router::new().route(
            "/hook",
            post(move |Json(body): Json<serde_json::Value>| async move {
                slot.lock().unwrap().push(body);
                "ok"
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let cfg = NotificationConfig {
            desktop: false,
            webhook_url: Some(format!("http://{addr}/hook")),
            on_approval: true,
            on_limit: true,
            on_finish: true,
        };
        let sent = dispatch(
            &cfg,
            NotifyKind::RunFinished,
            "run-7",
            "Run finished",
            "Completed with token Bearer secret_token_1234567890",
        )
        .await
        .unwrap();
        assert!(sent);

        let items = received.lock().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["event"], "run_finished");
        assert_eq!(items[0]["run_id"], "run-7");
        assert!(!items[0]["detail"].as_str().unwrap().contains("secret_token_1234567890"));
        srv.abort();
    }
}
