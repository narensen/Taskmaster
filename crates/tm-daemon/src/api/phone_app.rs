//! Updates for the phone app, from this computer to the phones paired with it.
//!
//! ```text
//! GET /api/phone/app        what is on offer: {page?, app?}
//! GET /api/phone/app/page   the phone's screens, signed by the person who builds the app
//! GET /api/phone/app/apk    the whole app
//! GET /get                  for a phone without the app: scan, install, connect
//! GET /get/taskmaster.apk   the same app, without signing in
//! ```
//!
//! `/get` is open to whoever can reach this computer, because a phone without the app has no token yet. It
//! gives away the app and nothing else: pairing still takes the one-time code, which the page reads from
//! behind the `#`, so it is never sent here.
//!
//! `scripts/phone-page.sh` and `scripts/android.sh` put the files in `$XDG_DATA_HOME/taskmaster/phone`.
//! The daemon only hands them out. The phone checks the signature against the key that signed the app it
//! runs, so nothing here has to be trusted with that.

use std::path::{Path, PathBuf};

use axum::Json;
use axum::body::Body;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

use super::fail;

fn shelf() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .map(|dir| dir.join("taskmaster/phone"))
}

/// What is on the shelf. A note without its file is left out, so a phone never asks for something that is not there.
async fn offer(dir: &Path) -> Value {
    let mut out = json!({});
    for (name, file) in [("page", "page.json"), ("app", "taskmaster.apk")] {
        let Ok(raw) = tokio::fs::read(dir.join(format!("{name}.offer.json"))).await else { continue };
        let Ok(mut note) = serde_json::from_slice::<Value>(&raw) else { continue };
        let Ok(meta) = tokio::fs::metadata(dir.join(file)).await else { continue };
        if note.is_object() {
            note["size"] = json!(meta.len());
            out[name] = note;
        }
    }
    out
}

pub async fn overview() -> Json<Value> {
    Json(match shelf() {
        Some(dir) => offer(&dir).await,
        None => json!({}),
    })
}

/// The page behind the QR code for a new phone.
pub async fn get_page() -> Response {
    let app = match shelf() {
        Some(dir) => offer(&dir).await["app"].take(),
        None => Value::Null,
    };
    let Some(page) = get_html(&app) else { return fail(StatusCode::NOT_FOUND, "no phone app here").into_response() };
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store"), (header::REFERRER_POLICY, "no-referrer")], page).into_response()
}

fn get_html(app: &Value) -> Option<String> {
    let version: String = app["version"].as_str()?.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')).take(20).collect();
    let size = app["size"].as_u64()?.div_ceil(1_000_000).to_string();
    Some(include_str!("../get.html").replace("__VERSION__", &version).replace("__SIZE__", &size))
}

pub async fn icon() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "max-age=3600")], include_bytes!("../get-icon.png").as_slice())
}

pub async fn page() -> Response {
    send("page.json", "application/json").await
}

pub async fn apk() -> Response {
    send("taskmaster.apk", "application/vnd.android.package-archive").await
}

/// In pieces, because the app is 50 MB and this may be the only thing the computer does.
async fn send(name: &str, kind: &'static str) -> Response {
    let Some(dir) = shelf() else { return fail(StatusCode::NOT_FOUND, "no phone app here").into_response() };
    let Ok(file) = tokio::fs::File::open(dir.join(name)).await else {
        return fail(StatusCode::NOT_FOUND, "no phone app here").into_response();
    };
    let size = file.metadata().await.map(|m| m.len()).unwrap_or(0);
    let pieces = futures_util::stream::unfold(file, |mut file| async move {
        let mut piece = vec![0u8; 64 * 1024];
        match file.read(&mut piece).await {
            Ok(0) => None,
            Ok(n) => {
                piece.truncate(n);
                Some((Ok(piece), file))
            }
            Err(err) => Some((Err(err), file)),
        }
    });
    (
        [(header::CONTENT_TYPE, kind.to_string()), (header::CONTENT_LENGTH, size.to_string()), (header::CACHE_CONTROL, "no-store".into())],
        Body::from_stream(pieces),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_phone_gets_a_page_only_when_there_is_an_app() {
        assert!(get_html(&Value::Null).is_none());
        let page = get_html(&json!({ "version": "2.17.0<b>", "size": 53_877_780 })).unwrap();
        assert!(page.contains("2.17.0b · 54 MB") && page.contains("Taskmaster-2.17.0b.apk") && !page.contains("__"));
    }

    #[tokio::test]
    async fn only_what_is_really_there_is_offered() {
        let dir = std::env::temp_dir().join(format!("tm-phone-app-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(offer(&dir).await, json!({}));
        std::fs::write(dir.join("page.offer.json"), r#"{"made":5,"needs":1,"sign":"x"}"#).unwrap();
        std::fs::write(dir.join("app.offer.json"), r#"{"code":9,"version":"2.11.0"}"#).unwrap();
        std::fs::write(dir.join("page.json"), "{}").unwrap();
        assert_eq!(offer(&dir).await, json!({ "page": { "made": 5, "needs": 1, "sign": "x", "size": 2 } }));
        std::fs::write(dir.join("page.offer.json"), "half a no").unwrap();
        assert_eq!(offer(&dir).await, json!({}));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
