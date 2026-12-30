//! Connecting things to this daemon: phones and other computers, other machines, and
//! outside agents.
//!
//! ```text
//! GET  /api/connect               how this daemon can be reached: one route per address
//! POST /api/connect/network       {mode?, open?} listen on LAN, Tailscale, or local only
//! POST /api/connect/anywhere      {on} let paired phones reach this computer from any network
//! POST /api/pairing               {label?, kind?, ttl_secs?} -> a one-time code and a link per route
//! GET  /api/devices               paired devices, with the caller marked `current`
//! POST /api/devices/{id}/rename   {label}
//! POST /api/devices/{id}/revoke   its token stops working at once
//! POST /api/devices/agent         {label} -> a token for an outside agent, shown once
//! POST /mcp                       the MCP server outside agents use (JSON-RPC over HTTP)
//! ```
//!
//! A link is `<route>/pair#code=<code>`: the code rides in the fragment, so it never reaches
//! a server log or a referrer, and the app removes it from the address bar once used.
//!
//! The MCP tools call the same handlers the web app does, so an agent gets the same checks,
//! the same refusals, and the same runs a person would.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::TcpListener;

use super::{App, Reply, fail, ok};
use crate::phone_link::PhoneLink;

/// One way to reach this daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    /// `this-computer`, `local-network`, `tailscale` or `network`.
    pub kind: &'static str,
    pub address: String,
    /// Ends in `/`.
    pub url: String,
}

/// What kind of address `ip` is, for a person choosing a link.
pub fn route_kind(ip: IpAddr) -> &'static str {
    match ip {
        IpAddr::V4(v4) if v4.is_loopback() => "this-computer",
        IpAddr::V4(v4) if super::is_tailscale(v4) => "tailscale",
        IpAddr::V4(v4) if v4.is_private() || v4.is_link_local() => "local-network",
        IpAddr::V6(v6) if v6.is_loopback() => "this-computer",
        _ => "network",
    }
}

/// [`lan_ipv4`], for the startup banner.
pub fn lan_route() -> Option<Ipv4Addr> {
    lan_ipv4()
}

/// The address other machines on the local network use for this one: the source address
/// of a route out. Connecting a UDP socket sends nothing.
fn lan_ipv4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    socket.connect(("192.0.2.1", 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// This machine's Tailscale IPv4 address and MagicDNS name, when Tailscale is running.
/// Cached with a 45 s TTL so polled connect endpoints never spawn `tailscale status` per request.
pub fn tailscale_identity() -> (Option<Ipv4Addr>, Option<String>) {
    type TailscaleCacheEntry = (Instant, (Option<Ipv4Addr>, Option<String>));
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<TailscaleCacheEntry>>> =
        std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(None));
    if let Some((at, ref val)) = *cache.lock().unwrap()
        && at.elapsed() < Duration::from_secs(45)
    {
        return val.clone();
    }
    let ip = super::tailscale_ipv4().ok();
    let result = if ip.is_none() {
        (None, None)
    } else {
        let dns = std::process::Command::new("tailscale")
            .args(["status", "--json", "--self", "--peers=false"])
            .output()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| serde_json::from_slice::<Value>(&out.stdout).ok())
            .and_then(|status| status["Self"]["DNSName"].as_str().map(|name| name.trim_end_matches('.').to_string()))
            .filter(|name| !name.is_empty());
        (ip, dns)
    };
    *cache.lock().unwrap() = Some((Instant::now(), result.clone()));
    result
}

fn url_for(ip: IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V6(v6) => format!("http://[{v6}]:{port}/"),
        IpAddr::V4(v4) => format!("http://{v4}:{port}/"),
    }
}

/// Every route to a daemon listening on `bind`, the most local first. `lan` and
/// `tailscale` are what this machine has; they matter only when it listens on every address.
pub fn routes(bind: SocketAddr, lan: Option<Ipv4Addr>, tailscale: Option<Ipv4Addr>) -> Vec<Route> {
    let port = bind.port();
    let mut out = Vec::new();
    let mut add = |ip: IpAddr| {
        let url = url_for(ip, port);
        if !out.iter().any(|route: &Route| route.url == url) {
            out.push(Route { kind: route_kind(ip), address: format!("{ip}:{port}"), url });
        }
    };
    if bind.ip().is_unspecified() {
        add(IpAddr::V4(Ipv4Addr::LOCALHOST));
        if let Some(ip) = lan {
            add(IpAddr::V4(ip));
        }
        if let Some(ip) = tailscale {
            add(IpAddr::V4(ip));
        }
    } else {
        add(bind.ip());
    }
    out
}

/// The routes for this daemon now. Tailscale is asked only when it could be a route.
async fn current_routes(app: &App) -> (Vec<Route>, Value) {
    let bind = app.addr;
    let wide = bind.ip().is_unspecified();
    let net_addr = app.network.lock().unwrap().as_ref().map(|(addr, _)| *addr);
    let tailnet_bound = matches!(bind.ip(), IpAddr::V4(ip) if super::is_tailscale(ip))
        || matches!(net_addr.map(|a| a.ip()), Some(IpAddr::V4(ip)) if super::is_tailscale(ip));
    let (ts_ip, ts_dns) = if wide || tailnet_bound {
        tokio::task::spawn_blocking(tailscale_identity).await.unwrap_or((None, None))
    } else {
        (None, None)
    };
    let lan = if wide { lan_ipv4() } else { None };
    let mut routes = routes(bind, lan, ts_ip);
    if let Some(net_addr) = net_addr {
        let url = url_for(net_addr.ip(), net_addr.port());
        if !routes.iter().any(|route| route.url == url) {
            routes.push(Route {
                kind: route_kind(net_addr.ip()),
                address: format!("{}:{}", net_addr.ip(), net_addr.port()),
                url,
            });
        }
    }
    if let (Some(dns), true) = (&ts_dns, wide || tailnet_bound) {
        let port = net_addr
            .filter(|a| matches!(a.ip(), IpAddr::V4(ip) if super::is_tailscale(ip)))
            .map(|a| a.port())
            .unwrap_or_else(|| bind.port());
        let url = format!("http://{dns}:{port}/");
        if !routes.iter().any(|route| route.url == url) {
            routes.push(Route { kind: "tailscale", address: format!("{dns}:{port}"), url });
        }
    }
    let tailscale = json!({ "running": ts_ip.is_some(), "ip": ts_ip.map(|ip| ip.to_string()), "dns": ts_dns });
    (routes, tailscale)
}

/// The best base URL for a phone to open (prefers a non-loopback route when available).
pub(super) async fn phone_base(app: &App) -> String {
    let (routes, _) = current_routes(app).await;
    routes
        .iter()
        .find(|route| route.kind != "this-computer")
        .or_else(|| routes.first())
        .map(|route| route.url.clone())
        .unwrap_or_else(|| url_for(app.addr.ip(), app.addr.port()))
}

fn addr_is_tailscale(addr: SocketAddr) -> bool {
    matches!(addr.ip(), IpAddr::V4(ip) if super::is_tailscale(ip))
}

impl App {
    /// Open a secondary listener on this computer's LAN (`"lan"`) or Tailscale (`"tailscale"`)
    /// IPv4 address so phones and other machines can connect without restarting the daemon.
    pub(super) async fn open_network_mode(&self, mode: &str) -> anyhow::Result<SocketAddr> {
        if self.addr.ip().is_unspecified() {
            return Ok(self.addr);
        }
        if mode == "tailscale" && addr_is_tailscale(self.addr) {
            self.close_network();
            return Ok(self.addr);
        }
        if mode == "lan" && !self.addr.ip().is_loopback() && !addr_is_tailscale(self.addr) {
            self.close_network();
            return Ok(self.addr);
        }
        if let Some((existing, _)) = self.network.lock().unwrap().as_ref() {
            let matches_mode = match mode {
                "tailscale" => addr_is_tailscale(*existing),
                _ => !addr_is_tailscale(*existing),
            };
            if matches_mode {
                return Ok(*existing);
            }
        }
        let Some(router) = self.router.get().cloned() else {
            bail!("the server is not ready yet");
        };
        let ip = match mode {
            "tailscale" => tokio::task::spawn_blocking(super::tailscale_ipv4)
                .await
                .context("failed to check tailscale")??,
            "lan" => lan_ipv4().context("this computer has no local-network address")?,
            other => bail!("unknown network mode `{other}`"),
        };
        let label = if mode == "tailscale" { "tailscale" } else { "local network" };
        let target = SocketAddr::from((IpAddr::V4(ip), self.addr.port()));
        let listener = match TcpListener::bind(target).await {
            Ok(listener) => listener,
            Err(_) => TcpListener::bind(SocketAddr::from((IpAddr::V4(ip), 0)))
                .await
                .with_context(|| format!("cannot bind {label} address {ip}"))?,
        };
        let bound = listener.local_addr().with_context(|| format!("the {label} listener has no address"))?;
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        let replaced = {
            let mut slot = self.network.lock().unwrap();
            let prev = slot.take();
            *slot = Some((bound, task));
            prev
        };
        if let Some((old_addr, old_task)) = replaced {
            old_task.abort();
            crate::log::note(&format!("closed previous network listener at {}", url_for(old_addr.ip(), old_addr.port())));
        }
        crate::log::note(&format!("opened {label} at {}", url_for(bound.ip(), bound.port())));
        Ok(bound)
    }

    /// Stop the secondary network listener, if one was opened from Connect.
    pub(super) fn close_network(&self) -> bool {
        if let Some((addr, task)) = self.network.lock().unwrap().take() {
            task.abort();
            crate::log::note(&format!("closed network listener at {}", url_for(addr.ip(), addr.port())));
            true
        } else {
            false
        }
    }
}

impl App {
    /// Lets paired phones reach this computer from any network. Does nothing when it is on already.
    pub(super) async fn open_phone_link(self: &Arc<Self>) -> anyhow::Result<Arc<PhoneLink>> {
        let _turn = self.phone_link_turn.lock().await;
        if let Some(link) = self.phone_link.lock().unwrap().clone() {
            return Ok(link);
        }
        let path = self.phone_link_path.clone().context("this daemon keeps no key for phones")?;
        let router = self.router.get().cloned().context("the server is not ready yet")?;
        let (known, waiting) = (Arc::downgrade(self), Arc::downgrade(self));
        let link = PhoneLink::open(
            &path,
            router,
            Arc::new(move |headers, token| Some(known.upgrade()?.identify_any(headers, token)?.id)),
            Arc::new(move |code| waiting.upgrade().is_some_and(|app| app.auth.offered(code))),
            self.offline,
        )
        .await?;
        let link = Arc::new(link);
        *self.phone_link.lock().unwrap() = Some(link.clone());
        crate::log::note("paired phones can reach this computer from anywhere");
        Ok(link)
    }

    async fn close_phone_link(&self) {
        let _turn = self.phone_link_turn.lock().await;
        let link = self.phone_link.lock().unwrap().take();
        if let Some(link) = link {
            link.close().await;
            crate::log::note("phones can no longer reach this computer from elsewhere");
        }
    }

    fn anywhere_json(&self) -> Value {
        let link = self.phone_link.lock().unwrap().clone();
        json!({
            "available": self.phone_link_path.is_some(),
            "on": link.is_some(),
            // Until a relay is found only a phone on the same network gets through.
            "far": link.as_ref().is_some_and(|link| link.address().relay.is_some()),
            "phones": link.as_ref().map_or(0, |link| link.phones()),
            // A paired phone keeps this up to date, so it still finds the way after this computer moved.
            "address": link.map(|link| link.address().json()),
        })
    }
}

/// `taskmaster://pair#…`: where this computer is, and the one-time code. The app opens it itself.
fn anywhere_route(app: &App, address: &crate::phone_link::Address, code: &str) -> Value {
    let status = app.supabase.status();
    let near: Vec<String> = address.near.iter().map(ToString::to_string).collect();
    let mut fields = url::form_urlencoded::Serializer::new(String::new());
    fields.append_pair("link", &address.id);
    if let Some(relay) = &address.relay {
        fields.append_pair("relay", relay);
    }
    fields.append_pair("near", &near.join(",")).append_pair("code", code).append_pair("name", &status.machine_name);
    // So a phone that already knows this computer through the cloud keeps one entry for it.
    if status.configured {
        fields.append_pair("machine", &status.machine_id);
    }
    json!({ "kind": "anywhere", "address": "any network", "url": format!("taskmaster://pair#{}", fields.finish()) })
}

#[derive(Deserialize)]
pub struct AnywhereBody {
    on: bool,
}

pub async fn set_anywhere(State(app): State<Arc<App>>, Json(body): Json<AnywhereBody>) -> Reply {
    if body.on {
        let link = app.open_phone_link().await.map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
        link.settle().await;
    } else {
        app.close_phone_link().await;
    }
    super::desk::save_setting(&app.project(), "connect", json!({ "anywhere": body.on }))
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    overview(State(app)).await
}

fn route_json(route: &Route) -> Value {
    json!({ "kind": route.kind, "address": route.address, "url": route.url })
}

pub async fn overview(State(app): State<Arc<App>>) -> Reply {
    let (mut routes, tailscale) = current_routes(&app).await;
    let public_url = app.owner_auth.public_url();
    if let Some(ref pub_url) = public_url {
        let trimmed = pub_url.trim_end_matches('/');
        let url_with_slash = format!("{trimmed}/");
        if !routes.iter().any(|r| r.url == url_with_slash) {
            routes.insert(
                0,
                Route {
                    kind: "public",
                    address: trimmed.to_string(),
                    url: url_with_slash,
                },
            );
        }
    }
    let only_here = routes.iter().all(|route| route.kind == "this-computer");
    let net_addr = app.network.lock().unwrap().as_ref().map(|(addr, _)| *addr);
    let network_mode = if public_url.is_some() {
        "public"
    } else if app.addr.ip().is_unspecified() {
        "all"
    } else if addr_is_tailscale(app.addr) || net_addr.is_some_and(addr_is_tailscale) {
        "tailscale"
    } else if net_addr.is_some() || !only_here {
        "lan"
    } else {
        "local"
    };
    let base = routes.first().map(|route| route.url.clone()).unwrap_or_default();
    let auth_status = app.owner_auth.status();
    ok(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "bind": app.addr.to_string(),
        "only_this_computer": only_here,
        "network_mode": network_mode,
        "can_disconnect": net_addr.is_some(),
        "public_url": public_url,
        "password_login_enabled": auth_status.password_login_enabled,
        "owner_username": auth_status.username_hint,
        "active_sessions": auth_status.active_sessions,
        "routes": routes.iter().map(route_json).collect::<Vec<_>>(),
        "tailscale": tailscale,
        "anywhere": app.anywhere_json(),
        "mcp_url": format!("{base}mcp"),
        "project": app.project().display().to_string(),
        "kinds": crate::auth::DEVICE_KINDS,
    }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct NetworkBody {
    open: Option<bool>,
    mode: Option<String>,
}

/// `POST /api/connect/network`: open or switch the secondary LAN/Tailscale listener, or close
/// back to this computer only, and remember the choice in settings.
pub async fn set_network(State(app): State<Arc<App>>, Json(body): Json<NetworkBody>) -> Reply {
    let action = match body.mode.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        Some("lan") => "lan",
        Some("tailscale") => "tailscale",
        Some("local" | "off" | "none") => "local",
        Some(other) => return Err(fail(StatusCode::BAD_REQUEST, format!("unknown network mode `{other}`"))),
        None => match body.open {
            Some(true) => "lan",
            Some(false) => "local",
            None => return Err(fail(StatusCode::BAD_REQUEST, "specify `mode` (`lan`, `tailscale`, or `local`) or `open`")),
        },
    };
    match action {
        "lan" | "tailscale" => {
            app.open_network_mode(action).await.map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
            super::desk::save_setting(&app.project(), "connect", json!({ "network": true, "mode": action }))
                .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
        }
        _ => {
            let had_secondary = app.close_network();
            if !app.addr.ip().is_loopback() && !had_secondary {
                return Err(fail(
                    StatusCode::CONFLICT,
                    "this daemon was started on the network; restart without --lan or --tailscale to close it",
                ));
            }
            let persist_mode = if app.addr.ip().is_loopback() {
                "local"
            } else if addr_is_tailscale(app.addr) {
                "tailscale"
            } else {
                "lan"
            };
            super::desk::save_setting(&app.project(), "connect", json!({ "network": false, "mode": persist_mode }))
                .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
        }
    }
    overview(State(app)).await
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct PairingBody {
    label: String,
    kind: String,
    ttl_secs: Option<u64>,
}

pub async fn create_pairing(State(app): State<Arc<App>>, body: Option<Json<PairingBody>>) -> Reply {
    let body = body.map(|Json(body)| body).unwrap_or_default();
    let ttl = body.ttl_secs.map(Duration::from_secs).unwrap_or(crate::auth::OFFER_TTL);
    let Some(offer) = app.auth.offer(&body.label, &body.kind, ttl)? else {
        return Err(fail(StatusCode::CONFLICT, "this daemon signs devices in with accounts, not pairing links"));
    };
    let (mut routes, _) = current_routes(&app).await;
    if let Some(pub_url) = app.owner_auth.public_url() {
        let trimmed = pub_url.trim_end_matches('/');
        let url_with_slash = format!("{trimmed}/");
        if !routes.iter().any(|r| r.url == url_with_slash) {
            routes.insert(0, Route { kind: "public", address: trimmed.to_string(), url: url_with_slash });
        }
    }
    let mut links: Vec<Value> = routes
        .iter()
        .map(|route| json!({ "kind": route.kind, "address": route.address, "url": format!("{}pair#code={}", route.url, offer.code) }))
        .collect();
    let link = app.phone_link.lock().unwrap().clone();
    if let Some(link) = link {
        links.insert(0, anywhere_route(&app, &link.address(), &offer.code));
    }
    crate::log::note(&format!("pairing link made for {}", if offer.label.is_empty() { "a device" } else { offer.label.as_str() }));
    ok(json!({ "code": offer.code, "label": offer.label, "kind": offer.kind, "expires_at": offer.expires_at, "links": links }))
}

/// The paired device or owner session behind this request.
fn caller(app: &App, headers: &HeaderMap) -> Option<String> {
    app.identify_any(headers, None).map(|principal| principal.id)
}

pub async fn devices(State(app): State<Arc<App>>, headers: HeaderMap) -> Reply {
    let me = caller(&app, &headers);
    let mut list: Vec<Value> = app
        .auth
        .devices()
        .into_iter()
        .map(|device| {
            let current = me.as_deref() == Some(device.id.as_str());
            let mut value = json!(device);
            value["current"] = json!(current);
            value
        })
        .collect();
    // The most recently seen first; this device on top.
    list.sort_by(|a, b| {
        b["current"].as_bool().cmp(&a["current"].as_bool()).then_with(|| b["last_seen"].as_str().unwrap_or("").cmp(a["last_seen"].as_str().unwrap_or("")))
    });
    ok(json!({ "devices": list }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct RenameBody {
    label: String,
}

pub async fn rename_device(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Json(body): Json<RenameBody>) -> Reply {
    if body.label.trim().is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "a device needs a name"));
    }
    if !app.auth.rename(&id, &body.label)? {
        return Err(fail(StatusCode::NOT_FOUND, "no such device"));
    }
    ok(json!({ "ok": true }))
}

pub async fn revoke_device(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Reply {
    if !app.auth.revoke(&id)? {
        return Err(fail(StatusCode::NOT_FOUND, "no such device"));
    }
    if let Some(link) = app.phone_link.lock().unwrap().as_ref() {
        link.cut(&id);
    }
    crate::log::note(&format!("device {id} revoked"));
    ok(json!({ "ok": true }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct ScopesBody {
    scopes: Vec<String>,
}

pub async fn set_device_scopes(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<ScopesBody>,
) -> Reply {
    if !app.auth.set_scopes(&id, &body.scopes)? {
        return Err(fail(StatusCode::NOT_FOUND, "no such device"));
    }
    let clean = crate::auth::sanitize_scopes(&body.scopes);
    ok(json!({ "ok": true, "id": id, "scopes": clean }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct AgentBody {
    label: String,
    scopes: Vec<String>,
}

pub async fn mint_agent(State(app): State<Arc<App>>, body: Option<Json<AgentBody>>) -> Reply {
    let body = body.map(|Json(b)| b).unwrap_or_default();
    let label = body.label;
    let Some(token) = app.auth.mint(&label, "agent")? else {
        return Err(fail(StatusCode::CONFLICT, "this daemon cannot make agent tokens"));
    };
    let id = app.auth.identify(&token).map(|principal| principal.id).unwrap_or_default();
    if !body.scopes.is_empty() && !id.is_empty() {
        let _ = app.auth.set_scopes(&id, &body.scopes);
    }
    let (routes, _) = current_routes(&app).await;
    let base = routes.first().map(|route| route.url.clone()).unwrap_or_default();
    // The name the device list keeps, which has no control characters, not what was sent.
    let named = app.auth.devices().into_iter().find(|device| device.id == id).map(|device| device.label).unwrap_or_default();
    crate::log::note(&format!("agent token made: {named}"));
    ok(json!({ "token": token, "id": id, "mcp_url": format!("{base}mcp") }))
}

// The MCP server for outside agents.

const PROTOCOL: &str = "2025-06-18";
/// How long `taskmaster_wait` may hold one call.
const WAIT_MAX: Duration = Duration::from_secs(600);

fn tools() -> Value {
    let run = json!({ "type": "string", "description": "The run id, such as run-1a2b3c4d" });
    let ro = json!({ "readOnlyHint": true, "destructiveHint": false });
    let rw = json!({ "readOnlyHint": false, "destructiveHint": false });
    let ui_run = json!({ "ui": { "resourceUri": "ui://taskmaster/run" } });
    json!([
        { "name": "taskmaster_list_runs",
          "description": "List this project's recent Taskmaster runs: id, phase, whether it is working or needs a person, and the first line of its request.",
          "annotations": ro,
          "inputSchema": { "type": "object", "properties": { "limit": { "type": "integer", "minimum": 1, "maximum": 50 } } } },
        { "name": "taskmaster_start_run",
          "description": "Start a Taskmaster run in the open project with the person's saved providers. mode: `agent` (one agent does it all), `code` (a master plans and parallel workers build), or `auto` (Taskmaster picks). With approve=false a planned run waits for approval; call taskmaster_approve or let the person approve in the app.",
          "annotations": rw,
          "_meta": ui_run,
          "inputSchema": { "type": "object", "required": ["prompt"], "properties": {
              "prompt": { "type": "string" },
              "mode": { "type": "string", "enum": ["auto", "code", "agent"] },
              "approve": { "type": "boolean", "description": "Build as soon as the plan is ready. Default false." } } } },
        { "name": "taskmaster_run_status",
          "description": "One run's phase, pages, spend, error and its link in the Taskmaster app.",
          "annotations": ro,
          "_meta": ui_run,
          "inputSchema": { "type": "object", "required": ["run"], "properties": { "run": run } } },
        { "name": "taskmaster_wait",
          "description": "Wait until a run stops working: done, failed, cancelled, or waiting on a person (a plan to approve or a risky tool call). Returns its status. timeout_secs defaults to 60, at most 600.",
          "annotations": ro,
          "inputSchema": { "type": "object", "required": ["run"], "properties": { "run": run, "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 600 } } } },
        { "name": "taskmaster_read_run",
          "description": "What a run did, kept short: the request, the plan, each agent's latest words and edited files, errors, and notes. max_chars defaults to 6000.",
          "annotations": ro,
          "_meta": ui_run,
          "inputSchema": { "type": "object", "required": ["run"], "properties": { "run": run, "max_chars": { "type": "integer", "minimum": 500, "maximum": 40000 } } } },
        { "name": "taskmaster_send_note",
          "description": "Send a note to a run. While it works, the master reads it before the next worker. On a finished run it starts a new turn below the last one; mode picks who takes it (agent, code or auto).",
          "annotations": rw,
          "inputSchema": { "type": "object", "required": ["run", "text"], "properties": {
              "run": run, "text": { "type": "string" },
              "to": { "type": "string", "description": "master (default), workers, page:<id>, reviewer or verifier" },
              "mode": { "type": "string", "enum": ["auto", "code", "agent"] } } } },
        { "name": "taskmaster_approve",
          "description": "Approve a run's plan so its workers start building.",
          "annotations": rw,
          "inputSchema": { "type": "object", "required": ["run"], "properties": { "run": run } } },
        { "name": "taskmaster_cancel",
          "description": "Stop a run now. Pages that passed stay; it can be resumed in the app.",
          "annotations": { "readOnlyHint": false, "destructiveHint": true },
          "inputSchema": { "type": "object", "required": ["run"], "properties": { "run": run } } },
        { "name": "taskmaster_preview",
          "description": "Start a run's live preview (its dev server, or the project's files) and return its address.",
          "annotations": ro,
          "inputSchema": { "type": "object", "required": ["run"], "properties": { "run": run } } },
        { "name": "taskmaster_list_bots",
          "description": "List Taskmaster's configured AI bots (built-in Chad and custom bots) with id, name, role, harness, model, and skills.",
          "annotations": ro,
          "inputSchema": { "type": "object", "properties": {} } },
        { "name": "taskmaster_ask_bot",
          "description": "Send a message to one Taskmaster bot (by bot_id, defaults to 'chad'), optionally continuing session_id, and optionally wait for its reply.",
          "annotations": rw,
          "inputSchema": { "type": "object", "required": ["prompt"], "properties": {
              "bot_id": { "type": "string", "description": "Bot id (default 'chad')" },
              "prompt": { "type": "string" },
              "session_id": { "type": "string", "description": "Optional prior comp-* session id to continue" },
              "wait": { "type": "boolean", "description": "Wait until the turn completes (default true)" },
              "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 120 } } } },
    ])
}

const MCP_APP_RUN_HTML: &str = r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>Taskmaster Run</title>
<style>
  :root{color-scheme:dark light;--bg:#0a0a0c;--card:#141418;--ink:#fafafa;--muted:#a1a1aa;--line:#27272a}
  @media(prefers-color-scheme:light){:root{--bg:#f8f8fa;--card:#fff;--ink:#111;--muted:#52525b;--line:#e4e4e7}}
  body{margin:0;padding:12px;font:13px/1.45 Inter,system-ui,sans-serif;background:var(--bg);color:var(--ink)}
  .card{border:1px solid var(--line);background:var(--card);border-radius:10px;padding:12px}
  .head{display:flex;justify-content:space-between;align-items:center;gap:8px;margin-bottom:8px}
  .mono{font-family:ui-monospace,SFMono-Regular,Menlo,monospace}
  .pill{font-size:11px;padding:2px 8px;border:1px solid var(--line);border-radius:999px;color:var(--muted)}
  .pages{display:grid;gap:6px;margin-top:8px}.page{display:flex;justify-content:space-between;padding:6px 8px;border:1px solid var(--line);border-radius:6px}
  .actions{display:flex;gap:8px;margin-top:10px}
  button{background:var(--ink);color:var(--bg);border:0;border-radius:6px;padding:6px 10px;font-weight:600;cursor:pointer}
  button.ghost{background:transparent;color:var(--ink);border:1px solid var(--line)}
</style></head><body><div class="card"><div class="head"><strong class="mono" id="rid">Taskmaster</strong><span class="pill" id="phase">ready</span></div>
<div id="state" style="color:var(--muted)">Waiting for run payload…</div><div class="pages" id="pages"></div>
<div class="actions"><button id="approve" hidden>Approve &amp; Build</button><button class="ghost" id="refresh" hidden>Refresh</button></div></div>
<script>
const post=(m,p)=>parent.postMessage({jsonrpc:"2.0",id:Date.now(),method:m,params:p},"*");
let curId="";
function draw(d){
  const s=d&&d.status?d.status:d; if(!s||!s.id)return; curId=s.id;
  document.getElementById("rid").textContent=s.id;
  document.getElementById("phase").textContent=s.phase||s.state||"ready";
  document.getElementById("state").textContent=s.state||"";
  document.getElementById("approve").hidden=(s.phase!=="awaiting_approval");
  document.getElementById("refresh").hidden=false;
  const wrap=document.getElementById("pages"); wrap.innerHTML="";
  (s.pages||[]).forEach(p=>{const row=document.createElement("div");row.className="page";const l=document.createElement("span");l.className="mono";l.textContent=p.id;const r=document.createElement("span");r.textContent=p.state;row.append(l,r);wrap.appendChild(row);});
}
window.addEventListener("message",ev=>{
  const m=ev.data; if(!m||m.jsonrpc!=="2.0")return;
  if(m.method==="ui/notifications/tool-result"&&m.params)draw(m.params.structuredContent||m.params);
});
document.getElementById("approve").onclick=()=>curId&&post("tools/call",{name:"taskmaster_approve",arguments:{run:curId}});
document.getElementById("refresh").onclick=()=>curId&&post("tools/call",{name:"taskmaster_run_status",arguments:{run:curId}});
post("ui/initialize",{appInfo:{name:"taskmaster-run",version:"1.0.0"}});
</script></body></html>"#;

fn mcp_resources() -> Value {
    json!([
        { "uri": "taskmaster://project/repomap", "name": "Repository Symbol Map", "description": "Compact AST/symbol map and scripts for the active workspace.", "mimeType": "text/markdown" },
        { "uri": "taskmaster://project/architecture", "name": "Architecture Summary", "description": "Cached .flow architectural graph summary.", "mimeType": "text/markdown" },
        { "uri": "taskmaster://project/errorography", "name": "Errorography Lessons", "description": "Recorded model failure signatures and verified fixes.", "mimeType": "application/json" },
        { "uri": "ui://taskmaster/run", "name": "Taskmaster Run Widget", "description": "Interactive MCP App UI for run status and plan approval.", "mimeType": "text/html;profile=mcp-app" }
    ])
}

fn read_mcp_resource(app: &App, uri: &str) -> Result<Value, String> {
    let project = app.project();
    match uri {
        "taskmaster://project/repomap" => {
            let text = crate::repomap::render(&project);
            Ok(json!({ "contents": [{ "uri": uri, "mimeType": "text/markdown", "text": text }] }))
        }
        "taskmaster://project/architecture" => {
            let text = std::fs::read_to_string(project.join(".flow").join("architecture.md"))
                .unwrap_or_else(|_| "No .flow/architecture.md generated yet.".into());
            Ok(json!({ "contents": [{ "uri": uri, "mimeType": "text/markdown", "text": text }] }))
        }
        "taskmaster://project/errorography" => {
            let raw = std::fs::read_to_string(project.join(".taskmaster").join("errorography.json"))
                .unwrap_or_else(|_| "[]".into());
            Ok(json!({ "contents": [{ "uri": uri, "mimeType": "application/json", "text": raw }] }))
        }
        "ui://taskmaster/run" => {
            Ok(json!({ "contents": [{ "uri": uri, "mimeType": "text/html;profile=mcp-app", "text": MCP_APP_RUN_HTML }] }))
        }
        other => Err(format!("unknown resource URI `{other}`")),
    }
}

fn mcp_prompts() -> Value {
    json!([
        { "name": "plan-feature", "description": "Plan an isolated multi-worktree build with explicit contracts.", "arguments": [{ "name": "goal", "required": true }] },
        { "name": "review-branch", "description": "Cross-model review of recent edits, taint flow, and tests.", "arguments": [{ "name": "focus", "required": false }] },
        { "name": "fix-ci", "description": "Diagnose failing checks cleanly and propose a targeted repair.", "arguments": [{ "name": "error", "required": true }] }
    ])
}

fn render_mcp_prompt(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "plan-feature" => {
            let goal = args["goal"].as_str().unwrap_or("the requested feature");
            Ok(json!({
                "description": "Plan an isolated multi-worktree build",
                "messages": [{ "role": "user", "content": { "type": "text", "text": format!("Plan and build cleanly in isolated worktrees with locked interfaces and Red/Green tests: {goal}") } }]
            }))
        }
        "review-branch" => {
            let focus = args["focus"].as_str().unwrap_or("diff correctness, security boundaries, and tests");
            Ok(json!({
                "description": "Review recent repository changes",
                "messages": [{ "role": "user", "content": { "type": "text", "text": format!("Review the current branch changes focusing on {focus}. Report concise, verified findings.") } }]
            }))
        }
        "fix-ci" => {
            let err = args["error"].as_str().unwrap_or("failing test or build step");
            Ok(json!({
                "description": "Triage and fix a failing CI check",
                "messages": [{ "role": "user", "content": { "type": "text", "text": format!("Inspect the failure root cause and apply the minimal fix with regression coverage:\n{err}") } }]
            }))
        }
        other => Err(format!("unknown prompt `{other}`")),
    }
}

/// The JSON body of a handler's reply, or its error sentence.
pub(crate) async fn body_of(reply: Reply) -> Result<Value, String> {
    match reply {
        Ok(response) => {
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024).await.map_err(|err| err.to_string())?;
            let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            if status.is_success() { Ok(value) } else { Err(value["error"].as_str().unwrap_or("refused").to_string()) }
        }
        Err(err) => Err(err.1),
    }
}

fn arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args[key].as_str().map(str::trim).filter(|value| !value.is_empty()).ok_or_else(|| format!("`{key}` is required"))
}

fn run_link(base: &str, id: &str) -> String {
    format!("{base}runs/{}", id)
}

/// A run as an outside agent needs it: short, and with where a person can look.
fn status_of(detail: &Value, base: &str) -> Value {
    let id = detail["id"].as_str().unwrap_or_default();
    let phase = detail["phase"].as_str().unwrap_or_default();
    let active = detail["active"].as_bool().unwrap_or(false);
    let waiting = detail["pending_approvals"].as_u64().unwrap_or(0);
    let state = if detail["cancelled"].as_bool().unwrap_or(false) {
        "cancelled"
    } else if waiting > 0 {
        "needs a person: a tool call waits for approval"
    } else if phase == "awaiting_approval" {
        "needs a person: the plan waits for approval"
    } else if active {
        "working"
    } else {
        phase
    };
    json!({
        "id": id,
        "state": state,
        "phase": phase,
        "active": active,
        "pages": detail["pages"].as_array().map(|pages| pages.iter().map(|p| json!({ "id": p["id"], "state": p["state"] })).collect::<Vec<_>>()),
        "error": detail["error"],
        "merged": detail["merged"],
        "branch": detail["branch"],
        "spent_usd": detail["spent"]["cost_usd"],
        "link": run_link(base, id),
    })
}

fn done_waiting(detail: &Value) -> bool {
    let active = detail["active"].as_bool().unwrap_or(false);
    let waiting = detail["pending_approvals"].as_u64().unwrap_or(0) > 0;
    !active || waiting || detail["phase"] == "awaiting_approval"
}

/// The last `max` characters of `text`, on a character boundary.
fn tail(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let skipped: String = text.chars().skip(count - max).collect();
    format!("…{skipped}")
}

/// A short account of a run: request, plan, each agent's latest words, notes.
fn summary(app: &App, id: &str, detail: &Value, max: usize) -> String {
    let mut out = String::new();
    out.push_str(&format!("Run {id}: {}\n", detail["phase"].as_str().unwrap_or("")));
    if let Some(prompt) = detail["prompt"].as_str() {
        out.push_str(&format!("Request: {}\n", tail(prompt.trim(), 1200)));
    }
    if let Some(plan) = detail["plan"].as_object() {
        if let Some(summary) = plan.get("summary").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            out.push_str(&format!("Plan: {summary}\n"));
        }
        for page in plan.get("pages").and_then(Value::as_array).cloned().unwrap_or_default() {
            out.push_str(&format!("- unit {} owns {}\n", page["id"].as_str().unwrap_or(""), page["owned_glob"].as_str().unwrap_or("")));
        }
    }
    if let Some(error) = detail["error"].as_str() {
        out.push_str(&format!("Error: {error}\n"));
    }
    // Each agent's last words and the files it wrote.
    let (_, entries) = app.live().read(id, 0);
    let mut agents: Vec<(String, String, Vec<String>)> = Vec::new();
    for entry in &entries {
        let agent = entry["agent"]["id"].as_str().unwrap_or("");
        if agent.is_empty() || agent == "runtime" || agent == "person" {
            continue;
        }
        let at = match agents.iter().position(|(name, _, _)| name == agent) {
            Some(at) => at,
            None => {
                agents.push((agent.to_string(), String::new(), Vec::new()));
                agents.len() - 1
            }
        };
        match entry["kind"].as_str().unwrap_or("") {
            "start" => agents[at].1.clear(),
            "text" => agents[at].1.push_str(entry["text"].as_str().unwrap_or("")),
            "tool_call" => {
                let name = entry["name"].as_str().unwrap_or("").to_lowercase();
                let target = entry["target"].as_str().unwrap_or("").to_string();
                let writes = ["write", "edit", "patch", "create"].iter().any(|w| name.contains(w));
                if writes && !target.is_empty() && !agents[at].2.contains(&target) {
                    agents[at].2.push(target);
                }
            }
            _ => {}
        }
    }
    for (agent, said, files) in &agents {
        out.push_str(&format!("\n[{agent}]\n"));
        if !files.is_empty() {
            out.push_str(&format!("edited: {}\n", files.iter().take(20).cloned().collect::<Vec<_>>().join(", ")));
        }
        let said = said.trim();
        if !said.is_empty() {
            out.push_str(&tail(said, 800));
            out.push('\n');
        }
    }
    let notes = app.live().notes(id);
    if !notes.is_empty() {
        out.push_str("\nNotes:\n");
        for note in notes.iter().rev().take(10) {
            out.push_str(&format!("- to {}: {}\n", note.to, tail(note.text.trim(), 300)));
        }
    }
    tail(&out, max)
}

async fn call_tool(app: &Arc<App>, name: &str, args: &Value) -> Result<Value, String> {
    let (routes, _) = current_routes(app).await;
    let base = routes.first().map(|route| route.url.clone()).unwrap_or_default();
    let detail = |id: String| async move { body_of(super::show_run(State(app.clone()), UrlPath(id)).await).await };
    match name {
        "taskmaster_list_runs" => {
            let limit = args["limit"].as_u64().unwrap_or(10).clamp(1, 50) as usize;
            let listed = body_of(super::list_runs(State(app.clone()), axum::extract::Query(super::RunsQuery::default()), axum::http::HeaderMap::new()).await).await?;
            let mut runs: Vec<Value> = listed["runs"].as_array().cloned().unwrap_or_default();
            runs.sort_by(|a, b| b["last_at"].as_str().unwrap_or("").cmp(a["last_at"].as_str().unwrap_or("")));
            Ok(json!({ "runs": runs.iter().take(limit).map(|run| {
                let mut status = status_of(run, &base);
                status["request"] = run["prompt_head"].clone();
                status
            }).collect::<Vec<_>>() }))
        }
        "taskmaster_start_run" => {
            let prompt = arg(args, "prompt")?;
            // A goal's check runs on this machine outside the agents' sandbox, so only the
            // person sets one, in the app.
            if crate::goals::extract_goal(prompt).1.is_some() {
                return Err("a /goal line is set in the Taskmaster app, not by an outside agent; send the prompt without it".into());
            }
            let request = json!({
                "prompt": prompt,
                "mode": args["mode"].as_str().unwrap_or("auto"),
                "yes": args["approve"].as_bool().unwrap_or(false),
            });
            let body: super::NewRun = serde_json::from_value(request).map_err(|err| err.to_string())?;
            let started = body_of(super::create_run(State(app.clone()), Json(body)).await).await?;
            let id = started["id"].as_str().unwrap_or_default().to_string();
            Ok(json!({ "id": id, "link": run_link(&base, &id), "next": "Call taskmaster_wait, then taskmaster_read_run." }))
        }
        "taskmaster_run_status" => Ok(status_of(&detail(arg(args, "run")?.to_string()).await?, &base)),
        "taskmaster_wait" => {
            let id = arg(args, "run")?.to_string();
            let limit = Duration::from_secs(args["timeout_secs"].as_u64().unwrap_or(60)).min(WAIT_MAX);
            let started = Instant::now();
            let mut watch_rx = app.live().watch(&id);
            loop {
                let _ = watch_rx.borrow_and_update();
                let now = detail(id.clone()).await?;
                if done_waiting(&now) || started.elapsed() >= limit {
                    let mut status = status_of(&now, &base);
                    status["waited_secs"] = json!(started.elapsed().as_secs());
                    status["timed_out"] = json!(!done_waiting(&now));
                    return Ok(status);
                }
                let remaining = limit.saturating_sub(started.elapsed());
                let wait = remaining.min(Duration::from_secs(2));
                tokio::select! {
                    _ = watch_rx.changed() => {}
                    _ = tokio::time::sleep(wait) => {}
                }
            }
        }
        "taskmaster_read_run" => {
            let id = arg(args, "run")?.to_string();
            let max = args["max_chars"].as_u64().unwrap_or(6000).clamp(500, 40_000) as usize;
            let now = detail(id.clone()).await?;
            Ok(json!({ "status": status_of(&now, &base), "summary": summary(app, &id, &now, max) }))
        }
        "taskmaster_send_note" => {
            let id = arg(args, "run")?.to_string();
            let body = json!({ "to": args["to"].as_str().unwrap_or("master"), "text": arg(args, "text")?, "mode": args["mode"] });
            let body: super::desk::NoteBody = serde_json::from_value(body).map_err(|err| err.to_string())?;
            let note = body_of(super::desk::add_note(State(app.clone()), UrlPath(id.clone()), Json(body)).await).await?;
            Ok(json!({ "note": note["id"], "status": status_of(&detail(id).await?, &base) }))
        }
        "taskmaster_approve" => {
            let id = arg(args, "run")?.to_string();
            body_of(super::approve_run(State(app.clone()), UrlPath(id.clone()), None).await).await?;
            Ok(status_of(&detail(id).await?, &base))
        }
        "taskmaster_cancel" => {
            let id = arg(args, "run")?.to_string();
            let body = axum::body::Bytes::from_static(br#"{"mode":"force"}"#);
            body_of(super::cancel_run(State(app.clone()), UrlPath(id.clone()), body).await).await?;
            Ok(json!({ "id": id, "cancelling": true }))
        }
        "taskmaster_preview" => {
            let id = arg(args, "run")?.to_string();
            let view = body_of(super::desk::start_preview(State(app.clone()), UrlPath(id)).await).await?;
            Ok(json!({ "state": view["state"], "url": view["url"], "note": view["reason"] }))
        }
        "taskmaster_list_bots" => {
            let bots = crate::bots::BotStore::global().list();
            Ok(json!({ "bots": bots }))
        }
        "taskmaster_ask_bot" => {
            let prompt = arg(args, "prompt")?.to_string();
            let body_val = json!({
                "task": prompt,
                "bot_id": args["bot_id"].as_str(),
                "parent_session_id": args["session_id"].as_str(),
            });
            let body: super::ops::StartComputerSessionBody =
                serde_json::from_value(body_val).map_err(|err| err.to_string())?;
            let started = body_of(super::ops::start_computer_session(State(app.clone()), Json(body)).await).await?;
            let sid = started["session"]["id"].as_str().unwrap_or_default().to_string();
            let wait = args["wait"].as_bool().unwrap_or(true);
            if wait && !sid.is_empty() {
                let limit = Duration::from_secs(args["timeout_secs"].as_u64().unwrap_or(60).clamp(1, 120));
                let started_at = Instant::now();
                loop {
                    if let Some(cur) = app.computer_team.get(&sid)
                        && cur.status != "running"
                    {
                        return Ok(json!({
                            "session_id": sid,
                            "bot_id": cur.bot_id,
                            "bot_name": cur.bot_name,
                            "status": cur.status,
                            "reply": cur.final_reply,
                            "error": cur.error,
                            "artifacts": cur.artifacts,
                            "ui_previews": cur.ui_previews,
                        }));
                    }
                    if started_at.elapsed() >= limit {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
            Ok(json!({
                "session_id": sid,
                "status": started["session"]["status"],
                "bot_id": started["session"]["bot_id"],
                "timed_out": wait,
            }))
        }
        other => Err(format!("no tool `{other}`")),
    }
}

/// `POST /mcp`: JSON-RPC from an outside agent. The router's guard has checked the token.
pub async fn mcp(State(app): State<Arc<App>>, body: String) -> Response {
    let Ok(message) = serde_json::from_str::<Value>(&body) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "not JSON" } }))).into_response();
    };
    let Some(id) = message.get("id").cloned() else {
        // A notification: nothing to answer.
        return StatusCode::ACCEPTED.into_response();
    };
    let params = &message["params"];
    let result = match message["method"].as_str().unwrap_or_default() {
        "initialize" => Ok(json!({
            "protocolVersion": params["protocolVersion"].as_str().unwrap_or(PROTOCOL),
            "capabilities": {
                "tools": {},
                "resources": { "subscribe": false, "listChanged": false },
                "prompts": { "listChanged": false },
                "experimental": { "io.modelcontextprotocol/ui": {} }
            },
            "serverInfo": { "name": "taskmaster", "version": env!("CARGO_PKG_VERSION") },
            "instructions": "Taskmaster builds software with coding agents on this machine. Start a run with taskmaster_start_run, \
                follow it with taskmaster_wait, read it with taskmaster_read_run, and steer it with taskmaster_send_note. \
                A person can watch every run at the link each tool returns.",
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools() })),
        "resources/list" => Ok(json!({ "resources": mcp_resources() })),
        "resources/read" => {
            let uri = params["uri"].as_str().unwrap_or_default().to_string();
            let app_bg = app.clone();
            let ctx = app.ctx();
            match tokio::task::spawn_blocking(move || {
                super::SCOPED_PROJECT.sync_scope(ctx, || read_mcp_resource(&app_bg, &uri))
            })
            .await
            {
                Ok(res) => res.map_err(|msg| (-32602, msg)),
                Err(err) => Err((-32603, err.to_string())),
            }
        }
        "prompts/list" => Ok(json!({ "prompts": mcp_prompts() })),
        "prompts/get" => {
            let name = params["name"].as_str().unwrap_or_default();
            render_mcp_prompt(name, &params["arguments"]).map_err(|msg| (-32602, msg))
        }
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            let called = call_tool(&app, name, &params["arguments"]).await;
            if name.starts_with("taskmaster_") {
                crate::log::note(&format!("outside agent called {name}{}", if called.is_err() { " (refused)" } else { "" }));
            }
            Ok(match called {
                Ok(value) => json!({
                    "content": [{ "type": "text", "text": serde_json::to_string_pretty(&value).unwrap_or_default() }],
                    "structuredContent": value,
                    "isError": false,
                }),
                Err(message) => json!({ "content": [{ "type": "text", "text": message }], "isError": true }),
            })
        }
        other => Err((-32601, format!("method not found: {other}"))),
    };
    let reply = match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
    };
    Json(reply).into_response()
}

/// The skill that teaches an outside agent these tools (A10), as shipped in the repository.
pub const SKILL: &str = include_str!("../../../../skills/taskmaster/SKILL.md");

/// `GET /skill.md`: the skill, for `curl … -o ~/.claude/skills/taskmaster/SKILL.md`. It holds
/// no secret, so it needs no token.
pub async fn skill() -> Response {
    ([(axum::http::header::CONTENT_TYPE, "text/markdown; charset=utf-8")], SKILL).into_response()
}

/// The tool names the MCP server offers, for the skill's own check.
#[cfg(test)]
pub fn tool_names() -> Vec<String> {
    tools().as_array().map(|list| list.iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// This server never pushes, so it offers no stream.
pub async fn mcp_no_stream() -> StatusCode {
    StatusCode::METHOD_NOT_ALLOWED
}

// --- Supabase Cloud Relay endpoints (all GET / POST to satisfy CORS & audit policy) ---

/// `GET /api/connect/supabase`: current Supabase relay status (never includes secret key).
pub async fn supabase_status(State(app): State<Arc<App>>) -> Reply {
    ok(json!(app.supabase.status()))
}

/// `GET /api/connect/supabase/migration`: SQL schema to run once in Supabase SQL Editor.
pub async fn supabase_migration() -> Reply {
    ok(json!({ "sql": crate::supabase::MIGRATION_SQL }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct SupabaseConfigBody {
    url: Option<String>,
    publishable_key: Option<String>,
    secret_key: Option<String>,
    clear_secret: Option<bool>,
    machine_name: Option<String>,
    enabled: Option<bool>,
}

/// `POST /api/connect/supabase`: configure URL/keys (secret goes to OS vault) and test connectivity.
pub async fn supabase_configure(
    State(app): State<Arc<App>>,
    Json(body): Json<SupabaseConfigBody>,
) -> Reply {
    let status = app
        .supabase
        .configure(
            &app,
            crate::supabase::SupabaseConfigureParams {
                url: body.url,
                publishable_key: body.publishable_key,
                secret_key: body.secret_key,
                clear_secret: body.clear_secret.unwrap_or(false),
                machine_name: body.machine_name,
                enabled: body.enabled,
            },
        )
        .await
        .map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
    ok(json!(status))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct SupabaseDisconnectBody {
    clear_secret: Option<bool>,
}

/// `POST /api/connect/supabase/disconnect`: disable cloud relay and optionally remove vaulted secret.
pub async fn supabase_disconnect(
    State(app): State<Arc<App>>,
    body: Option<Json<SupabaseDisconnectBody>>,
) -> Reply {
    let clear = body.and_then(|Json(b)| b.clear_secret).unwrap_or(false);
    let status = app
        .supabase
        .disconnect(clear)
        .await
        .map_err(|err| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")))?;
    ok(json!(status))
}

/// `POST /api/connect/supabase/sync`: trigger an immediate sync cycle and return updated status.
pub async fn supabase_sync(State(app): State<Arc<App>>) -> Reply {
    let _ = app.supabase.sync_once(&app).await;
    ok(json!(app.supabase.status()))
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct SupabasePairBody {
    label: String,
    ttl_secs: Option<u64>,
}

/// `POST /api/connect/supabase/pair`: create a paired phone credential & one-time claim offer.
pub async fn supabase_pair(
    State(app): State<Arc<App>>,
    body: Option<Json<SupabasePairBody>>,
) -> Reply {
    let body = body.map(|Json(b)| b).unwrap_or_default();
    let res = app
        .supabase
        .pair_phone(&body.label, body.ttl_secs.unwrap_or(600))
        .await
        .map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
    ok(json!(res))
}

/// `POST /api/connect/supabase/phones/{id}/revoke`: revoke a phone in Postgres RLS & Supabase Auth.
pub async fn supabase_revoke_phone(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
) -> Reply {
    let revoked = app
        .supabase
        .revoke_phone(&id)
        .await
        .map_err(|err| fail(StatusCode::BAD_REQUEST, format!("{err:#}")))?;
    if !revoked {
        return Err(fail(StatusCode::NOT_FOUND, "no such paired phone"));
    }
    ok(json!({ "ok": true }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_follow_the_bind_address() {
        let lan = Some(Ipv4Addr::new(192, 168, 1, 20));
        let ts = Some(Ipv4Addr::new(100, 101, 102, 103));
        let here = routes("127.0.0.1:8737".parse().unwrap(), lan, ts);
        assert_eq!(here.len(), 1);
        assert_eq!((here[0].kind, here[0].url.as_str()), ("this-computer", "http://127.0.0.1:8737/"));

        let wide = routes("0.0.0.0:8737".parse().unwrap(), lan, ts);
        let kinds: Vec<&str> = wide.iter().map(|r| r.kind).collect();
        assert_eq!(kinds, vec!["this-computer", "local-network", "tailscale"]);
        assert_eq!(wide[1].url, "http://192.168.1.20:8737/");
        assert_eq!(wide[2].url, "http://100.101.102.103:8737/");

        let tailnet = routes("100.101.102.103:9000".parse().unwrap(), lan, ts);
        assert_eq!((tailnet.len(), tailnet[0].kind), (1, "tailscale"));
        assert_eq!(route_kind("8.8.8.8".parse().unwrap()), "network");
        assert_eq!(route_kind("10.1.2.3".parse().unwrap()), "local-network");
    }

    #[test]
    fn a_long_text_keeps_its_end() {
        assert_eq!(tail("abcdef", 10), "abcdef");
        assert_eq!(tail("abcdef", 3), "…def");
        assert_eq!(tail("ééééé", 2), "…éé");
    }
}
