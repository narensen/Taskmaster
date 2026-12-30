//! Direct owner login, session cookies, password rotation, and public remote URL routes.
//!
//! ```text
//! GET  /api/auth/status                login configuration & current session status (public)
//! POST /api/auth/setup                 create initial owner credentials (unconfigured + loopback or authenticated)
//! POST /api/auth/login                 username + password login -> bearer token + HttpOnly cookie (rate-limited)
//! POST /api/auth/logout                revoke current login session & clear cookie
//! POST /api/auth/password              rotate owner password (authenticated)
//! GET  /api/auth/sessions              list active owner login sessions (authenticated)
//! POST /api/auth/sessions/{id}/revoke  revoke one owner login session (authenticated)
//! POST /api/auth/public-url            set/clear public HTTPS URL for direct remote control without Tailscale
//! ```

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use super::{App, Reply, bearer, fail, ok};
use crate::owner_auth::{
    AuthIdentity, LoginError, SESSION_COOKIE_NAME, SESSION_TTL, clear_session_cookie,
    extract_cookie, format_session_cookie,
};

fn is_https_request(headers: &HeaderMap, app: &App) -> bool {
    if headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("https"))
    {
        return true;
    }
    app.owner_auth
        .public_url()
        .is_some_and(|u| u.starts_with("https://"))
        && !is_loopback_host(headers)
}

fn is_loopback_host(headers: &HeaderMap) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return true;
    };
    let bare = host.split(':').next().unwrap_or(host).trim().to_ascii_lowercase();
    matches!(bare.as_str(), "localhost" | "127.0.0.1" | "::1" | "[::1]")
}

fn client_rate_key(headers: &HeaderMap) -> String {
    if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok())
        && let Some(first) = xff.split(',').next().map(str::trim).filter(|s| !s.is_empty())
    {
        return first.to_string();
    }
    if let Some(real) = headers.get("x-real-ip").and_then(|v| v.to_str().ok())
        && !real.trim().is_empty()
    {
        return real.trim().to_string();
    }
    headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("local")
        .to_string()
}

pub(super) fn identify_request(app: &App, headers: &HeaderMap) -> Option<(crate::auth::Principal, Option<AuthIdentity>)> {
    if let Some(tok) = bearer(headers) {
        if let Some(id) = app.owner_auth.identify_bearer(tok) {
            return Some((id.principal.clone(), Some(id)));
        }
        if let Some(principal) = app.auth.identify(tok) {
            return Some((principal, None));
        }
    }
    if let Some(cookie_hdr) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok())
        && let Some(raw) = extract_cookie(cookie_hdr, SESSION_COOKIE_NAME)
        && let Some(id) = app.owner_auth.identify_cookie(raw)
    {
        return Some((id.principal.clone(), Some(id)));
    }
    None
}

/// Verify CSRF safety for cookie-authenticated state-changing requests.
pub(super) fn csrf_ok_for_cookie(headers: &HeaderMap, identity: &AuthIdentity) -> bool {
    if !identity.via_cookie {
        return true;
    }
    if let Some(sent) = headers.get("x-tm-csrf").and_then(|v| v.to_str().ok())
        && crate::owner_auth::constant_time_eq(sent.trim().as_bytes(), identity.csrf_token.as_bytes())
    {
        return true;
    }
    // Same-origin fallback: require Origin header (if present) to match Host.
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
            return false;
        };
        let stripped = origin
            .strip_prefix("https://")
            .or_else(|| origin.strip_prefix("http://"))
            .unwrap_or(origin)
            .trim_end_matches('/');
        return stripped.eq_ignore_ascii_case(host);
    }
    // Without Origin (e.g. non-browser client sending Cookie), require explicit X-TM-CSRF.
    false
}

/// `GET /api/auth/status` — public login capability & active session check.
pub async fn status(State(app): State<Arc<App>>, headers: HeaderMap) -> Reply {
    let view = app.owner_auth.status();
    let authed = identify_request(&app, &headers);
    let session_info = authed.as_ref().and_then(|(_, id)| {
        id.as_ref().map(|s| {
            json!({
                "id": s.session_id,
                "username": s.username,
                "via_cookie": s.via_cookie,
                "csrf_token": s.csrf_token,
            })
        })
    });
    ok(json!({
        "configured": view.configured,
        "password_login_enabled": view.password_login_enabled,
        "username_hint": view.username_hint,
        "public_url": view.public_url,
        "active_sessions": view.active_sessions,
        "authenticated": authed.is_some(),
        "session": session_info,
        "can_setup": !view.configured && (authed.is_some() || is_loopback_host(&headers)),
    }))
}

#[derive(Deserialize)]
pub struct SetupBody {
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub public_url: Option<String>,
}

/// `POST /api/auth/setup` — initialize owner login credentials.
pub async fn setup(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<SetupBody>,
) -> Response {
    let authed = identify_request(&app, &headers).is_some();
    if app.owner_auth.is_configured() {
        return fail(
            StatusCode::CONFLICT,
            "owner login is already configured; sign in and use /api/auth/password to change it",
        )
        .into_response();
    }
    if !authed && !is_loopback_host(&headers) {
        return fail(
            StatusCode::FORBIDDEN,
            "initial password setup requires localhost access or an existing paired device token",
        )
        .into_response();
    }
    let app_bg = app.clone();
    let username = body.username;
    let password = body.password;
    let label = body.label;
    let kind = body.kind;
    let grant = match tokio::task::spawn_blocking(move || {
        app_bg
            .owner_auth
            .setup_owner(&username, &password, &label, &kind, false)
    })
    .await
    {
        Ok(Ok(g)) => g,
        Ok(Err(err)) => return fail(StatusCode::BAD_REQUEST, format!("{err:#}")).into_response(),
        Err(err) => return fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err}")).into_response(),
    };
    if let Some(url) = body.public_url
        && let Err(err) = app.owner_auth.set_public_url(Some(url))
    {
        return fail(StatusCode::BAD_REQUEST, format!("{err:#}")).into_response();
    }
    let secure = is_https_request(&headers, &app);
    let cookie = format_session_cookie(&grant.cookie_value, SESSION_TTL.as_secs(), secure);
    let mut resp = Json(json!({
        "token": grant.token,
        "csrf_token": grant.csrf_token,
        "session": grant.session,
        "username": grant.session.username,
        "public_url": app.owner_auth.public_url(),
    }))
    .into_response();
    if let Ok(val) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().append(header::SET_COOKIE, val);
    }
    resp
}

#[derive(Deserialize)]
pub struct LoginBody {
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub kind: String,
}

/// `POST /api/auth/login` — rate-limited username + password login.
pub async fn login(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<LoginBody>,
) -> Response {
    let client_key = client_rate_key(&headers);
    let app_bg = app.clone();
    let username = body.username;
    let password = body.password;
    let label = body.label;
    let kind = body.kind;
    let login_res = match tokio::task::spawn_blocking(move || {
        app_bg
            .owner_auth
            .login(&username, &password, &label, &kind, &client_key)
    })
    .await
    {
        Ok(res) => res,
        Err(err) => return fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err}")).into_response(),
    };
    match login_res {
        Ok(grant) => {
            let secure = is_https_request(&headers, &app);
            let cookie = format_session_cookie(&grant.cookie_value, SESSION_TTL.as_secs(), secure);
            let mut resp = Json(json!({
                "token": grant.token,
                "csrf_token": grant.csrf_token,
                "session": grant.session,
                "username": grant.session.username,
            }))
            .into_response();
            if let Ok(val) = HeaderValue::from_str(&cookie) {
                resp.headers_mut().append(header::SET_COOKIE, val);
            }
            resp
        }
        Err(LoginError::NotConfigured) => fail(
            StatusCode::BAD_REQUEST,
            "password login is not configured on this daemon yet",
        )
        .into_response(),
        Err(LoginError::InvalidCredentials) => {
            fail(StatusCode::UNAUTHORIZED, "invalid username or password").into_response()
        }
        Err(LoginError::RateLimited { retry_after_secs }) => {
            let mut resp = fail(
                StatusCode::TOO_MANY_REQUESTS,
                format!("too many failed login attempts; retry in {retry_after_secs}s"),
            )
            .into_response();
            if let Ok(val) = HeaderValue::from_str(&retry_after_secs.to_string()) {
                resp.headers_mut().insert(header::RETRY_AFTER, val);
            }
            resp
        }
        Err(LoginError::Internal(err)) => {
            fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")).into_response()
        }
    }
}

/// `POST /api/auth/logout` — revoke active login session (if any) and clear cookie.
pub async fn logout(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    let mut revoked = false;
    if let Some((_, Some(id))) = identify_request(&app, &headers) {
        revoked = app.owner_auth.revoke_session(&id.session_id).unwrap_or(false);
    }
    let secure = is_https_request(&headers, &app);
    let mut resp = Json(json!({ "ok": true, "revoked": revoked })).into_response();
    if let Ok(val) = HeaderValue::from_str(&clear_session_cookie(secure)) {
        resp.headers_mut().append(header::SET_COOKIE, val);
    }
    resp
}

#[derive(Deserialize)]
pub struct PasswordBody {
    pub current_password: String,
    pub new_password: String,
    #[serde(default)]
    pub new_username: Option<String>,
    #[serde(default = "default_true")]
    pub revoke_other_sessions: bool,
}

fn default_true() -> bool {
    true
}

/// `POST /api/auth/password` — rotate owner password (authenticated).
pub async fn change_password(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(body): Json<PasswordBody>,
) -> Reply {
    let keep = identify_request(&app, &headers).and_then(|(_, id)| id.map(|s| s.session_id));
    let app_bg = app.clone();
    tokio::task::spawn_blocking(move || {
        app_bg.owner_auth.change_password(
            &body.current_password,
            body.new_username.as_deref(),
            &body.new_password,
            body.revoke_other_sessions,
            keep.as_deref(),
        )
    })
    .await
    .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err}")))?
    .map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
    ok(json!({ "ok": true, "status": app.owner_auth.status() }))
}

/// `GET /api/auth/sessions` — list active login sessions.
pub async fn list_sessions(State(app): State<Arc<App>>, headers: HeaderMap) -> Reply {
    let current = identify_request(&app, &headers).and_then(|(_, id)| id.map(|s| s.session_id));
    ok(json!({
        "sessions": app.owner_auth.list_sessions(),
        "current_session_id": current,
    }))
}

/// `POST /api/auth/sessions/{id}/revoke` — revoke a login session immediately.
pub async fn revoke_session(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    let removed = app
        .owner_auth
        .revoke_session(&id)
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    if !removed {
        return Err(fail(StatusCode::NOT_FOUND, format!("no active session `{id}`")));
    }
    ok(json!({ "ok": true, "id": id }))
}

#[derive(Deserialize)]
pub struct PublicUrlBody {
    pub public_url: Option<String>,
}

/// `POST /api/auth/public-url` — set or clear the public HTTPS endpoint for direct remote control.
pub async fn set_public_url(
    State(app): State<Arc<App>>,
    Json(body): Json<PublicUrlBody>,
) -> Reply {
    let saved = app
        .owner_auth
        .set_public_url(body.public_url)
        .map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
    ok(json!({ "ok": true, "public_url": saved }))
}
