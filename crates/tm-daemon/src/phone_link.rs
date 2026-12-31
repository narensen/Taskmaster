//! A phone's own road to this computer, from the same room or from far away.
//!
//! The two find each other by key and talk over one encrypted QUIC connection (iroh). On the
//! same Wi-Fi it goes straight across. Further away it goes straight too when the networks let
//! it, and through a relay that cannot read it when they do not.
//!
//! What arrives here is plain HTTP, one request road per stream, handed to the same router as
//! any other request. But it comes from outside, whatever it says about itself:
//!
//! - Only `GET /api/health` and pairing with a one-time code are open to a stranger.
//! - Everything else needs a paired device's token, before any handler runs.
//! - The `Host` and forwarding headers are replaced, so nothing here can pass for a person
//!   sitting at this computer.
//! - Removing a device closes the connections it used.
//!
//! Off until the person turns it on, since finding each other from afar asks relay and lookup
//! servers of the iroh project. In offline mode only the local network is used.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Context;
use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use iroh::address_lookup::AddrFilter;
use iroh::endpoint::{Connection, QuicTransportConfig, presets};
use iroh::{Endpoint, RelayUrl, SecretKey, TransportAddr};
use iroh_mdns_address_lookup::MdnsAddressLookup;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Names the conversation. A phone that speaks another version is turned away by the handshake.
pub const ALPN: &[u8] = b"taskmaster/phone/1";
/// The name this computer answers to on the local network: `_taskmaster._udp`.
const LOCAL_NAME: &str = "taskmaster";
/// Phones and strangers together. A person has a few phones.
const MAX_CONNECTIONS: usize = 32;
/// Requests at once from one phone.
const MAX_STREAMS: u32 = 64;
/// A connection that has shown no paired device by then is closed.
const STRANGER_SECS: u64 = 90;
/// Wrong or right, this many tries to pair in ten minutes, over all connections.
const MAX_PAIRINGS: usize = 6;
const PAIRING_WINDOW: Duration = Duration::from_secs(600);

/// `~/.taskmaster/phone_link.json`, readable by its owner only.
pub fn default_path() -> Option<PathBuf> {
    crate::settings::home_dir().map(|home| home.join(".taskmaster").join("phone_link.json"))
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// This computer's private key, base64url. Its public half is the address phones keep.
    key: String,
    /// The same port again after a restart, so an address a phone remembers still works.
    port: u16,
}

impl Kept {
    fn open(path: &Path) -> anyhow::Result<(Kept, SecretKey)> {
        let mut kept: Kept = match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Kept::default(),
            Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
        };
        if kept.key.is_empty() {
            kept.key = URL_SAFE_NO_PAD.encode(crate::secret::random_bytes(32)?);
            kept.save(path)?;
        }
        let bytes: [u8; 32] = URL_SAFE_NO_PAD
            .decode(&kept.key)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .with_context(|| format!("the key in {} is damaged", path.display()))?;
        Ok((kept, SecretKey::from_bytes(&bytes)))
    }

    fn save(&self, path: &Path) -> anyhow::Result<()> {
        use std::io::Write;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let _ = std::fs::remove_file(&tmp);
        let mut open = std::fs::OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(0o600);
        }
        let mut file = open.open(&tmp)?;
        file.write_all(serde_json::to_string_pretty(self)?.as_bytes())?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

/// Finds the paired device behind a request: from its headers, or from the `?token=` a stream uses.
pub type Identify = Arc<dyn Fn(&HeaderMap, Option<&str>) -> Option<String> + Send + Sync>;
/// Whether a one-time code was made and still waits for its device.
pub type Offered = Arc<dyn Fn(&str) -> bool + Send + Sync>;

struct Guest {
    connection: Connection,
    devices: HashSet<String>,
}

#[derive(Default)]
struct Door {
    guests: Mutex<HashMap<u64, Guest>>,
    pairings: Mutex<VecDeque<Instant>>,
    next: AtomicU64,
}

impl Door {
    /// Whether one more try to pair may be made now.
    fn may_pair(&self) -> bool {
        let mut tries = self.pairings.lock().unwrap();
        while tries.front().is_some_and(|at| at.elapsed() > PAIRING_WINDOW) {
            tries.pop_front();
        }
        if tries.len() >= MAX_PAIRINGS {
            return false;
        }
        tries.push_back(Instant::now());
        true
    }
}

pub struct PhoneLink {
    endpoint: Endpoint,
    door: Arc<Door>,
    task: tokio::task::JoinHandle<()>,
    steering: Option<tokio::task::JoinHandle<()>>,
}

impl PhoneLink {
    /// Opens the road. With `local_only` nothing outside the local network is asked.
    pub async fn open(path: &Path, router: Router, identify: Identify, offered: Offered, local_only: bool) -> anyhow::Result<Self> {
        let (mut kept, key) = Kept::open(path)?;
        let endpoint = match bind(&key, kept.port, local_only).await {
            Ok(endpoint) => endpoint,
            // Another program took the port meanwhile.
            Err(_) if kept.port != 0 => bind(&key, 0, local_only).await?,
            Err(err) => return Err(err),
        };
        let port = endpoint.bound_sockets().iter().find(|a| a.is_ipv4()).map_or(0, SocketAddr::port);
        if port != 0 && port != kept.port {
            kept.port = port;
            kept.save(path)?;
        }
        match MdnsAddressLookup::builder()
            .service_name(LOCAL_NAME)
            .addr_filter(AddrFilter::ip_only())
            // One question to the local network every so often. The answer to a phone's own question is at once.
            .discovery_cadence(Duration::from_secs(30))
            .build(endpoint.id())
        {
            Ok(local) => {
                if let Ok(lookup) = endpoint.address_lookup() {
                    lookup.add(local);
                }
            }
            Err(err) => crate::log::note(&format!("phones cannot look this computer up on the local network: {err}")),
        }
        let door = Arc::new(Door::default());
        let task = tokio::spawn(accept(endpoint.clone(), door.clone(), router, identify, offered));
        let steering = (!local_only).then(|| tokio::spawn(steer(endpoint.clone())));
        Ok(PhoneLink { endpoint, door, task, steering })
    }

    /// What a phone needs to find this computer. None of it opens anything by itself.
    pub fn address(&self) -> Address {
        let addr = self.endpoint.addr();
        let relay = addr.relay_urls().next().map(|url| url.to_string().trim_end_matches('/').to_string());
        let mut near: Vec<SocketAddr> = Vec::new();
        for at in &addr.addrs {
            if let TransportAddr::Ip(ip) = at {
                near.push(*ip);
            }
        }
        // Home addresses first, and few of them: this goes into a QR code.
        near.retain(|a| worth_giving(a.ip()));
        near.sort_by_key(|a| (rank(a.ip()), *a));
        near.truncate(4);
        Address { id: self.endpoint.id().to_string(), relay, near }
    }

    /// Waits a little for the relay, so the first link made after turning this on works from afar.
    pub async fn settle(&self) {
        let _ = tokio::time::timeout(Duration::from_secs(5), self.endpoint.online()).await;
    }

    pub fn phones(&self) -> usize {
        self.door.guests.lock().unwrap().values().filter(|g| !g.devices.is_empty()).count()
    }

    pub fn ports(&self) -> Vec<u16> {
        self.endpoint.bound_sockets().iter().map(SocketAddr::port).collect()
    }

    /// Closes every connection a removed device used.
    pub fn cut(&self, device: &str) {
        self.door.guests.lock().unwrap().retain(|_, guest| {
            let theirs = guest.devices.contains(device);
            if theirs {
                guest.connection.close(1u32.into(), b"removed");
            }
            !theirs
        });
    }

    pub async fn close(&self) {
        if let Some(steering) = &self.steering {
            steering.abort();
        }
        self.endpoint.close().await;
        self.task.abort();
    }
}

#[derive(Debug, Clone)]
pub struct Address {
    pub id: String,
    pub relay: Option<String>,
    pub near: Vec<SocketAddr>,
}

impl Address {
    pub fn json(&self) -> Value {
        json!({ "id": self.id, "relay": self.relay, "near": self.near.iter().map(ToString::to_string).collect::<Vec<_>>() })
    }
}

fn worth_giving(ip: IpAddr) -> bool {
    match ip {
        // 172.17 to 172.31 are what container networks on this computer use.
        IpAddr::V4(v4) => !(v4.is_loopback() || v4.is_unspecified() || (v4.octets()[0] == 172 && (17..32).contains(&v4.octets()[1]))),
        IpAddr::V6(v6) => !(v6.is_loopback() || v6.is_unspecified() || (v6.segments()[0] & 0xffc0) == 0xfe80),
    }
}

fn rank(ip: IpAddr) -> u8 {
    match ip {
        IpAddr::V4(v4) if v4.is_private() => 0,
        IpAddr::V4(_) => 1,
        IpAddr::V6(_) => 2,
    }
}

async fn bind(key: &SecretKey, port: u16, local_only: bool) -> anyhow::Result<Endpoint> {
    let transport = QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(MAX_STREAMS.into())
        .max_concurrent_uni_streams(0u32.into())
        .build();
    let builder = if local_only { Endpoint::builder(presets::Minimal) } else { Endpoint::builder(presets::N0) };
    builder
        .secret_key(key.clone())
        .alpns(vec![ALPN.to_vec()])
        .transport_config(transport)
        .bind_addr((Ipv4Addr::UNSPECIFIED, port))
        .context("no address to listen on")?
        .bind()
        .await
        .context("the phone connection could not be opened")
}

/// Keeps this computer at the relay nearest to it.
///
/// iroh times its relays over UDP and takes the fastest that answers. From some networks the nearest one
/// does not answer that, although it works, and a phone far away would talk by way of another continent.
/// So the relays are timed here too, the way they are used: four short connections when the network
/// changed, else once an hour. When iroh chose one much too far it is left with the nearest alone, for it
/// goes back to the far one otherwise. The others return when the nearest is gone.
async fn steer(endpoint: Endpoint) {
    let all = iroh::defaults::prod::default_relay_map();
    let relays: Vec<RelayUrl> = all.urls();
    loop {
        endpoint.online().await;
        // The relays that tell this computer its own address have answered by then.
        tokio::time::sleep(Duration::from_secs(2)).await;
        let times = futures_util::future::join_all(relays.iter().map(|url| async move { (url.clone(), time_to(url).await) })).await;
        let times: HashMap<RelayUrl, Duration> = times.into_iter().filter_map(|(url, time)| Some((url, time?))).collect();
        let here = endpoint.addr();
        let nearest = here.relay_urls().next().and_then(|home| nearer(home, &times));
        // The address the far relays saw. It stays good without them where the router keeps the port as it is.
        let port = endpoint.bound_sockets().iter().find(|a| a.is_ipv4()).map(SocketAddr::port);
        let seen = here.ip_addrs().copied().find(|a| nearest.is_some() && Some(a.port()) == port && is_public(a.ip()));
        if let Some(nearest) = &nearest {
            for url in relays.iter().filter(|url| *url != nearest) {
                endpoint.remove_relay(url).await;
            }
            if let Some(seen) = seen {
                endpoint.add_external_addr(seen).await;
            }
        }
        let own = || endpoint.addr().ip_addrs().map(SocketAddr::ip).filter(|ip| !is_public(*ip)).collect::<HashSet<_>>();
        let was = own();
        for _ in 0..60 {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let online = tokio::time::timeout(Duration::from_secs(5), endpoint.online()).await.is_ok();
            if endpoint.is_closed() || !online || own() != was {
                break;
            }
        }
        if endpoint.is_closed() {
            return;
        }
        if nearest.is_some() {
            if let Some(seen) = seen {
                endpoint.remove_external_addr(&seen).await;
            }
            for url in &relays {
                if let Some(config) = all.get(url) {
                    endpoint.insert_relay(url.clone(), config).await;
                }
            }
        }
    }
}

/// A connection to the relay's own port, as one there and back.
async fn time_to(relay: &RelayUrl) -> Option<Duration> {
    let host = relay.host_str()?.trim_end_matches('.').to_string();
    let limit = Duration::from_secs(3);
    let at = tokio::time::timeout(limit, tokio::net::lookup_host((host, 443))).await.ok()?.ok()?.next()?;
    let start = Instant::now();
    tokio::time::timeout(limit, tokio::net::TcpStream::connect(at)).await.ok()?.ok()?;
    Some(start.elapsed())
}

/// The nearest relay, when the chosen one is at least twice as far.
fn nearer(home: &RelayUrl, times: &HashMap<RelayUrl, Duration>) -> Option<RelayUrl> {
    let (nearest, best) = times.iter().min_by_key(|(_, time)| **time)?;
    (home != nearest && times.get(home).is_none_or(|now| *now >= *best * 2)).then(|| nearest.clone())
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let shared = v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1]);
            !(v4.is_private() || v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() || shared)
        }
        IpAddr::V6(_) => false,
    }
}

async fn accept(endpoint: Endpoint, door: Arc<Door>, router: Router, identify: Identify, offered: Offered) {
    while let Some(incoming) = endpoint.accept().await {
        if door.guests.lock().unwrap().len() >= MAX_CONNECTIONS {
            incoming.refuse();
            continue;
        }
        let (door, router, identify, offered) = (door.clone(), router.clone(), identify.clone(), offered.clone());
        tokio::spawn(async move {
            let Ok(Ok(connection)) = tokio::time::timeout(Duration::from_secs(15), incoming).await else { return };
            let number = door.next.fetch_add(1, Ordering::Relaxed);
            {
                let mut guests = door.guests.lock().unwrap();
                if guests.len() >= MAX_CONNECTIONS {
                    connection.close(2u32.into(), b"busy");
                    return;
                }
                guests.insert(number, Guest { connection: connection.clone(), devices: HashSet::new() });
            }
            let gate = Gate { door: door.clone(), number, from: connection.remote_id().to_string(), identify, offered };
            receive(&connection, gate, router).await;
            door.guests.lock().unwrap().remove(&number);
        });
    }
}

async fn receive(connection: &Connection, gate: Gate, router: Router) {
    let (door, number) = (gate.door.clone(), gate.number);
    let service = router.layer(middleware::from_fn_with_state(Arc::new(gate), pass));
    {
        let connection = connection.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = tokio::time::sleep(Duration::from_secs(STRANGER_SECS)) => {
                    let known = door.guests.lock().unwrap().get(&number).is_some_and(|g| !g.devices.is_empty());
                    if !known {
                        connection.close(3u32.into(), b"no device");
                    }
                }
                _ = connection.closed() => {}
            }
        });
    }
    while let Ok((send, recv)) = connection.accept_bi().await {
        let service = TowerToHyperService::new(service.clone());
        tokio::spawn(async move {
            let _ = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                // Longer than a phone keeps an idle one, so it is never closed under a request on its way.
                .header_read_timeout(Duration::from_secs(400))
                .serve_connection(TokioIo::new(tokio::io::join(recv, send)), service)
                .with_upgrades()
                .await;
        });
    }
}

struct Gate {
    door: Arc<Door>,
    number: u64,
    from: String,
    identify: Identify,
    offered: Offered,
}

fn no(status: StatusCode, why: &str) -> Response {
    (status, axum::Json(json!({ "error": why }))).into_response()
}

/// Every request from a phone comes through here first.
async fn pass(axum::extract::State(gate): axum::extract::State<Arc<Gate>>, mut request: Request, next: Next) -> Response {
    let headers = request.headers_mut();
    for name in ["forwarded", "x-real-ip", "x-forwarded-host", "x-forwarded-proto", "x-forwarded-port"] {
        headers.remove(name);
    }
    headers.insert(header::HOST, HeaderValue::from_static("phone.taskmaster.invalid"));
    if let Ok(from) = HeaderValue::from_str(&gate.from) {
        headers.insert(HeaderName::from_static("x-forwarded-for"), from);
    }
    let path = request.uri().path();
    if request.method() == Method::GET && path == "/api/health" {
        return next.run(request).await;
    }
    if request.method() == Method::POST && path == "/api/pair" {
        return pair(&gate, request, next).await;
    }
    if !path.starts_with("/api/") {
        return no(StatusCode::NOT_FOUND, "not here");
    }
    let token = request.uri().query().and_then(|query| {
        url::form_urlencoded::parse(query.as_bytes()).find(|(name, _)| name == "token").map(|(_, value)| value.into_owned())
    });
    let Some(device) = (gate.identify)(request.headers(), token.as_deref()) else {
        return no(StatusCode::UNAUTHORIZED, "a token is required");
    };
    match gate.door.guests.lock().unwrap().get_mut(&gate.number) {
        Some(guest) => {
            guest.devices.insert(device);
        }
        // Its device was removed while this request was on its way.
        None => return no(StatusCode::UNAUTHORIZED, "a token is required"),
    }
    next.run(request).await
}

/// Only a code that was made for one device and still waits for it, and only a few tries. A wrong
/// one stops here, so guessing from afar cannot use up the tries of the person at the screen.
async fn pair(gate: &Gate, request: Request, next: Next) -> Response {
    let (parts, body) = request.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 4096).await else {
        return no(StatusCode::BAD_REQUEST, "too long");
    };
    if !gate.door.may_pair() {
        return no(StatusCode::TOO_MANY_REQUESTS, "too many tries; wait ten minutes");
    }
    let known = serde_json::from_slice::<Value>(&bytes).ok().and_then(|value| value["code"].as_str().map(|code| (gate.offered)(code)));
    if known != Some(true) {
        return no(StatusCode::UNAUTHORIZED, "that code was refused");
    }
    next.run(Request::from_parts(parts, Body::from(bytes))).await
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_far_relay_is_left_for_the_nearest_but_a_near_enough_one_is_kept() {
        let url = |name: &str| -> super::RelayUrl { format!("https://{name}.example.").parse().unwrap() };
        let times = [("asia", 45), ("west", 230), ("east", 280), ("near", 70)]
            .map(|(name, ms)| (url(name), std::time::Duration::from_millis(ms)))
            .into_iter()
            .collect();
        assert_eq!(super::nearer(&url("west"), &times), Some(url("asia")));
        assert_eq!(super::nearer(&url("asia"), &times), None);
        assert_eq!(super::nearer(&url("near"), &times), None, "no steering over a small difference");
        assert_eq!(super::nearer(&url("gone"), &times), Some(url("asia")), "a relay that does not answer is no home");
        assert_eq!(super::nearer(&url("west"), &std::collections::HashMap::new()), None);
    }

    use super::*;
    use crate::api::{Server, ServerOptions};
    use crate::auth::PairingAuth;
    use crate::store::Records;
    use iroh::EndpointAddr;

    struct Home(PathBuf);
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The daemon, its printed code and its base address. Nothing outside this computer is asked.
    async fn daemon(home: &Home) -> (Server, String) {
        let project = home.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let auth = Arc::new(PairingAuth::new(Records::files(&project)).unwrap());
        let code = auth.code().to_string();
        let mut options = ServerOptions::new(&project, "127.0.0.1:0".parse().unwrap(), auth);
        options.skills = home.0.join("skills");
        options.phone_link = Some(home.0.join("phone_link.json"));
        options.offline = true;
        (Server::serve(options).await.unwrap(), code)
    }

    fn home() -> Home {
        Home(std::env::temp_dir().join(format!("tm-link-{}", crate::secret::random_hex(6).unwrap())))
    }

    async fn local(server: &Server, token: Option<&str>, method: &str, path: &str, body: Value) -> (u16, Value) {
        let addr = server.url.trim_start_matches("http://").trim_end_matches('/').to_string();
        let stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        ask(stream, token, method, path, "", body).await
    }

    async fn ask(
        mut io: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
        token: Option<&str>,
        method: &str,
        path: &str,
        extra: &str,
        body: Value,
    ) -> (u16, Value) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let body = if body.is_null() { String::new() } else { body.to_string() };
        let token = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
        let head = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nConnection: close\r\n{token}{extra}Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        io.write_all(head.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        io.read_to_end(&mut answer).await.unwrap();
        let text = String::from_utf8_lossy(&answer).into_owned();
        let status = text.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
        let json = text.find('{').and_then(|i| text.rfind('}').map(|j| &text[i..=j])).and_then(|s| serde_json::from_str(s).ok());
        (status, json.unwrap_or(Value::Null))
    }

    /// The phone's side: one connection, a stream for each request.
    struct Phone(Endpoint, Connection);
    impl Phone {
        async fn call(url: &str) -> Phone {
            let fields: HashMap<String, String> =
                url::form_urlencoded::parse(url.split_once('#').unwrap().1.as_bytes()).into_owned().collect();
            let port = fields["near"].split(',').next().unwrap().rsplit(':').next().unwrap().parse().unwrap();
            let addr = EndpointAddr::new(fields["link"].parse().unwrap()).with_ip_addr(SocketAddr::from(([127, 0, 0, 1], port)));
            let endpoint = Endpoint::bind(presets::Minimal).await.unwrap();
            let connection = endpoint.connect(addr, ALPN).await.unwrap();
            Phone(endpoint, connection)
        }

        async fn ask(&self, token: Option<&str>, method: &str, path: &str, body: Value) -> (u16, Value) {
            let (send, recv) = self.1.open_bi().await.unwrap();
            // It may claim to be this computer. That is not believed.
            ask(tokio::io::join(recv, send), token, method, path, "X-Forwarded-Proto: https\r\nX-Real-IP: 127.0.0.1\r\n", body).await
        }
    }

    #[tokio::test]
    async fn a_phone_pairs_from_outside_and_a_stranger_reaches_nothing() {
        let home = home();
        let (server, printed) = daemon(&home).await;
        let (_, me) = local(&server, None, "POST", "/api/pair", json!({ "code": printed })).await;
        let me = me["token"].as_str().unwrap().to_string();

        // Off until it is turned on, and then every pairing link has a way in from anywhere.
        let (_, off) = local(&server, Some(&me), "POST", "/api/pairing", json!({ "kind": "phone" })).await;
        assert!(off["links"].as_array().unwrap().iter().all(|l| l["kind"] != "anywhere"));
        let (status, view) = local(&server, Some(&me), "POST", "/api/connect/anywhere", json!({ "on": true })).await;
        assert_eq!((status, view["anywhere"]["on"].as_bool()), (200, Some(true)), "{view}");
        let (_, offer) = local(&server, Some(&me), "POST", "/api/pairing", json!({ "kind": "phone", "label": "Pixel" })).await;
        assert_eq!(offer["links"][0]["kind"], "anywhere");

        let phone = Phone::call(offer["links"][0]["url"].as_str().unwrap()).await;
        assert_eq!(phone.ask(None, "GET", "/api/health", Value::Null).await.0, 200);
        for (method, path) in [
            ("GET", "/api/computer/sessions"),
            ("GET", "/api/auth/status"),
            ("POST", "/api/auth/setup"),
            ("POST", "/api/auth/login"),
            ("POST", "/api/runners/register"),
            ("GET", "/api/health/../connect"),
            ("GET", "/"),
            ("GET", "/portal/abc"),
            ("GET", "/metrics"),
        ] {
            let body = if method == "POST" { json!({ "username": "eve", "password": "correct horse battery" }) } else { Value::Null };
            let (status, _) = phone.ask(None, method, path, body).await;
            assert!(matches!(status, 401 | 404), "{method} {path} answered {status}");
        }
        // The short code on this computer's screen is not a way in from outside.
        assert_eq!(phone.ask(None, "POST", "/api/pair", json!({ "code": printed })).await.0, 401);

        let (status, paired) = phone.ask(None, "POST", "/api/pair", json!({ "code": offer["code"], "kind": "phone" })).await;
        assert_eq!(status, 200);
        let token = paired["token"].as_str().unwrap().to_string();
        assert_eq!(phone.ask(Some(&token), "GET", "/api/computer/sessions", Value::Null).await.0, 200);
        assert_eq!(phone.ask(None, "GET", "/api/computer/sessions", Value::Null).await.0, 401);

        // Removing it closes the line at once, and its token opens nothing on a new one.
        let (_, devices) = local(&server, Some(&me), "GET", "/api/devices", Value::Null).await;
        let id = devices["devices"].as_array().unwrap().iter().find(|d| d["label"] == "Pixel").unwrap()["id"].as_str().unwrap().to_string();
        assert_eq!(local(&server, Some(&me), "POST", &format!("/api/devices/{id}/revoke"), json!({})).await.0, 200);
        tokio::time::timeout(Duration::from_secs(5), phone.1.closed()).await.expect("the line stays open");
        let again = Phone::call(offer["links"][0]["url"].as_str().unwrap()).await;
        assert_eq!(again.ask(Some(&token), "GET", "/api/computer/sessions", Value::Null).await.0, 401);

        // Turned off, nothing answers.
        local(&server, Some(&me), "POST", "/api/connect/anywhere", json!({ "on": false })).await;
        tokio::time::timeout(Duration::from_secs(5), again.1.closed()).await.expect("still open after turning it off");
        phone.0.close().await;
        again.0.close().await;
    }

    #[tokio::test]
    async fn guessing_from_outside_stops_early_and_never_locks_pairing_here() {
        let home = home();
        let (server, printed) = daemon(&home).await;
        let (_, me) = local(&server, None, "POST", "/api/pair", json!({ "code": printed })).await;
        let me = me["token"].as_str().unwrap().to_string();
        local(&server, Some(&me), "POST", "/api/connect/anywhere", json!({ "on": true })).await;
        let (_, offer) = local(&server, Some(&me), "POST", "/api/pairing", json!({})).await;
        let phone = Phone::call(offer["links"][0]["url"].as_str().unwrap()).await;
        let mut said = Vec::new();
        for _ in 0..12 {
            said.push(phone.ask(None, "POST", "/api/pair", json!({ "code": "AAAABBBBCCCCDDDD" })).await.0);
        }
        assert_eq!(said.iter().filter(|s| **s == 401).count(), MAX_PAIRINGS);
        assert_eq!(said.last(), Some(&429));
        assert_eq!(local(&server, None, "POST", "/api/pair", json!({ "code": printed })).await.0, 200);
        phone.0.close().await;
    }

    #[test]
    fn the_key_stays_the_same_and_only_its_owner_can_read_it() {
        let home = home();
        let path = home.0.join("phone_link.json");
        let first = Kept::open(&path).unwrap().1.public();
        assert_eq!(Kept::open(&path).unwrap().1.public(), first);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::write(&path, r#"{"key":"broken"}"#).unwrap();
        assert!(Kept::open(&path).is_err());
    }
}
