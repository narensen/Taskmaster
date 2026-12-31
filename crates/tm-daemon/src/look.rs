//! Local HTTP/1.1 preview proxy ("looking glass") for coding threads.
//!
//! Serves a local dev server from a port of its own with `/__taskmaster_look.js`
//! injected into UTF-8 HTML pages so the Code screen can inspect an iframe on another origin.

use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use url::{Host, Url};

pub const SCRIPT_PATH: &str = "/__taskmaster_look.js";
const SCRIPT_BODY: &str = include_str!("look.js");
const SCRIPT_TAG: &[u8] = b"<script src=\"/__taskmaster_look.js\"></script>";

const MAX_PROXIES: usize = 16;
const DEFAULT_IDLE: Duration = Duration::from_secs(10 * 60);
const DEFAULT_SWEEP: Duration = Duration::from_secs(15);
const MAX_HTML_BYTES: usize = 8 * 1024 * 1024;
const MAX_HEAD_BYTES: usize = 64 * 1024;
const MAX_HEADERS: usize = 128;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const KEEPALIVE_IDLE: Duration = Duration::from_secs(15);
const STREAM_CHUNK: usize = 16 * 1024;

/// Monotonic millisecond clock, injectable for idle-eviction tests.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
}

struct SystemClock(Instant);

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        self.0.elapsed().as_millis().min(u64::MAX as u128) as u64
    }
}

/// Result of opening (or reusing) a looking-glass proxy for a thread and target origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    pub url: String,
    pub origin: String,
    pub port: u16,
}

#[derive(Debug, Clone)]
struct Target {
    origin_key: String,
    host_header: String,
    origin_header: String,
    dial: Vec<SocketAddr>,
}

struct ProxyEntry {
    port: u16,
    active_conns: Arc<AtomicUsize>,
    last_activity_ms: Arc<AtomicU64>,
    shutdown: watch::Sender<bool>,
}

impl ProxyEntry {
    fn stop(&self) {
        let _ = self.shutdown.send(true);
    }
}

struct Inner {
    proxies: Mutex<HashMap<(String, String), Arc<ProxyEntry>>>,
    clock: Arc<dyn Clock>,
    idle_ms: u64,
    sweep_interval: Duration,
    sweep_started: AtomicBool,
    sweep_stop: watch::Sender<bool>,
}

impl Inner {
    fn reap_idle(&self) {
        let now = self.clock.now_ms();
        let mut removed = Vec::new();
        {
            let mut map = self.proxies.lock().unwrap();
            map.retain(|_, entry| {
                let active = entry.active_conns.load(Ordering::Acquire);
                let last = entry.last_activity_ms.load(Ordering::Acquire);
                if active == 0 && now.saturating_sub(last) >= self.idle_ms {
                    removed.push(Arc::clone(entry));
                    false
                } else {
                    true
                }
            });
        }
        for entry in removed {
            entry.stop();
        }
    }
}

/// Manages up to 16 local preview proxies keyed by `(thread_id, target_origin)`.
pub struct Look {
    inner: Arc<Inner>,
}

impl Default for Look {
    fn default() -> Self {
        Self::new()
    }
}

impl Look {
    pub fn new() -> Self {
        Self::with_clock(Arc::new(SystemClock(Instant::now())), DEFAULT_IDLE, DEFAULT_SWEEP)
    }

    pub fn with_clock(clock: Arc<dyn Clock>, idle: Duration, sweep_interval: Duration) -> Self {
        let (sweep_stop, _) = watch::channel(false);
        Look {
            inner: Arc::new(Inner {
                proxies: Mutex::new(HashMap::new()),
                clock,
                idle_ms: idle.as_millis().min(u64::MAX as u128) as u64,
                sweep_interval,
                sweep_started: AtomicBool::new(false),
                sweep_stop,
            }),
        }
    }

    /// Open a proxy for `thread_id` and `raw_url`, or reuse the existing one for that thread and target origin.
    pub async fn open(&self, thread_id: &str, raw_url: &str, forbidden_ports: &[u16]) -> Result<Opened, String> {
        let (target, mut parsed) = parse_target(raw_url, forbidden_ports)?;
        let key = (thread_id.to_string(), target.origin_key.clone());

        self.inner.reap_idle();

        {
            let map = self.inner.proxies.lock().unwrap();
            let own_proxy = map.values().any(|entry| entry.port == parsed.port_or_known_default().unwrap_or(80));
            if own_proxy {
                return Err("The preview cannot open its own proxy port.".into());
            }
            if let Some(existing) = map.get(&key) {
                existing.last_activity_ms.store(self.inner.clock.now_ms(), Ordering::Release);
                return Ok(build_opened(&mut parsed, existing.port));
            }
        }

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|err| format!("Could not open a local preview port: {err}."))?;
        let port = listener
            .local_addr()
            .map_err(|err| format!("Could not read the local preview port: {err}."))?
            .port();

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let active_conns = Arc::new(AtomicUsize::new(0));
        let last_activity_ms = Arc::new(AtomicU64::new(self.inner.clock.now_ms()));

        let entry = Arc::new(ProxyEntry {
            port,
            active_conns: Arc::clone(&active_conns),
            last_activity_ms: Arc::clone(&last_activity_ms),
            shutdown: shutdown_tx,
        });

        let evicted = {
            let mut map = self.inner.proxies.lock().unwrap();
            if let Some(existing) = map.get(&key) {
                existing.last_activity_ms.store(self.inner.clock.now_ms(), Ordering::Release);
                let existing_port = existing.port;
                drop(map);
                entry.stop();
                return Ok(build_opened(&mut parsed, existing_port));
            }
            let evicted = if map.len() >= MAX_PROXIES {
                evict_longest_idle(&mut map)
            } else {
                None
            };
            map.insert(key, Arc::clone(&entry));
            evicted
        };
        if let Some(old) = evicted {
            old.stop();
        }

        self.ensure_sweeper();

        let clock = Arc::clone(&self.inner.clock);
        tokio::spawn(run_proxy(listener, port, target, active_conns, last_activity_ms, clock, shutdown_rx));

        Ok(build_opened(&mut parsed, port))
    }

    /// Stop every proxy belonging to `thread_id`.
    pub fn close_thread(&self, thread_id: &str) {
        let mut removed = Vec::new();
        {
            let mut map = self.inner.proxies.lock().unwrap();
            map.retain(|(tid, _), entry| {
                if tid == thread_id {
                    removed.push(Arc::clone(entry));
                    false
                } else {
                    true
                }
            });
        }
        for entry in removed {
            entry.stop();
        }
    }

    /// Stop every running proxy and the idle sweeper.
    pub fn close_all(&self) {
        let _ = self.inner.sweep_stop.send(true);
        let removed: Vec<Arc<ProxyEntry>> = {
            let mut map = self.inner.proxies.lock().unwrap();
            map.drain().map(|(_, entry)| entry).collect()
        };
        for entry in removed {
            entry.stop();
        }
    }

    #[cfg(test)]
    fn count(&self) -> usize {
        self.inner.proxies.lock().unwrap().len()
    }

    fn ensure_sweeper(&self) {
        if self.inner.sweep_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let inner = Arc::downgrade(&self.inner);
        let interval = self.inner.sweep_interval;
        let mut stop = self.inner.sweep_stop.subscribe();
        // 4 sweeps/min x <=16 proxies = <=64 atomic checks/min.
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(interval);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = tick.tick() => {
                        let Some(inner) = inner.upgrade() else { break };
                        inner.reap_idle();
                    }
                    changed = stop.changed() => {
                        if changed.is_err() || *stop.borrow() {
                            break;
                        }
                    }
                }
            }
        });
    }
}

impl Drop for Look {
    fn drop(&mut self) {
        self.close_all();
    }
}

fn evict_longest_idle(map: &mut HashMap<(String, String), Arc<ProxyEntry>>) -> Option<Arc<ProxyEntry>> {
    // Prefer an idle proxy with no open connections; fall back to the oldest activity overall.
    let victim = map
        .iter()
        .min_by_key(|(_, entry)| {
            let busy = entry.active_conns.load(Ordering::Acquire) > 0;
            let last = entry.last_activity_ms.load(Ordering::Acquire);
            (busy, last)
        })
        .map(|(k, _)| k.clone())?;
    map.remove(&victim)
}

/// Cookies belong to a name, whatever the port, so a page opened as `localhost` stays on
/// `localhost` and the person stays signed in to their own app.
fn build_opened(parsed: &mut Url, port: u16) -> Opened {
    let name = match parsed.host_str() {
        Some(host) if host.eq_ignore_ascii_case("localhost") => "localhost",
        _ => "127.0.0.1",
    };
    let _ = parsed.set_host(Some(name));
    let _ = parsed.set_port(Some(port));
    Opened {
        url: parsed.to_string(),
        origin: format!("http://{name}:{port}"),
        port,
    }
}

fn parse_target(raw: &str, forbidden_ports: &[u16]) -> Result<(Target, Url), String> {
    let trimmed = raw.trim();
    let parsed = Url::parse(trimmed)
        .map_err(|_| "Enter a full http:// address on this computer, such as http://localhost:5173.".to_string())?;
    if parsed.scheme() != "http" {
        return Err("Only http:// addresses on this computer can be opened in the preview.".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Remove the username and password from the preview address.".into());
    }
    let port = parsed.port_or_known_default().unwrap_or(80);
    let (host_lower, dial) = match parsed.host() {
        Some(Host::Domain(d)) if d.eq_ignore_ascii_case("localhost") => (
            "localhost",
            vec![
                SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
                SocketAddr::from((Ipv6Addr::LOCALHOST, port)),
            ],
        ),
        Some(Host::Ipv4(ip)) if ip == Ipv4Addr::LOCALHOST => (
            "127.0.0.1",
            vec![SocketAddr::from((Ipv4Addr::LOCALHOST, port))],
        ),
        Some(Host::Ipv4(ip)) if ip == Ipv4Addr::UNSPECIFIED => (
            "0.0.0.0",
            vec![SocketAddr::from((Ipv4Addr::LOCALHOST, port))],
        ),
        Some(Host::Ipv6(ip)) if ip == Ipv6Addr::LOCALHOST => (
            "[::1]",
            vec![SocketAddr::from((Ipv6Addr::LOCALHOST, port))],
        ),
        _ => {
            return Err(
                "Only addresses on this computer (localhost, 127.0.0.1, [::1], or 0.0.0.0) can be opened in the preview."
                    .into(),
            );
        }
    };
    if forbidden_ports.contains(&port) {
        return Err("The preview cannot open Taskmaster's own port.".into());
    }
    let host_header = if port == 80 {
        host_lower.to_string()
    } else {
        format!("{host_lower}:{port}")
    };
    let origin_header = format!("http://{host_header}");
    let origin_key = format!("http://{host_lower}:{port}");
    Ok((Target { origin_key, host_header, origin_header, dial }, parsed))
}

async fn run_proxy(
    listener: TcpListener,
    proxy_port: u16,
    target: Target,
    active_conns: Arc<AtomicUsize>,
    last_activity_ms: Arc<AtomicU64>,
    clock: Arc<dyn Clock>,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { break };
                let _ = stream.set_nodelay(true);
                let target = target.clone();
                let active_conns = Arc::clone(&active_conns);
                let last_activity_ms = Arc::clone(&last_activity_ms);
                let clock = Arc::clone(&clock);
                let shutdown_conn = shutdown.clone();
                tokio::spawn(async move {
                    serve_connection(stream, proxy_port, target, active_conns, last_activity_ms, clock, shutdown_conn).await;
                });
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
        }
    }
}

struct ActiveGuard {
    active_conns: Arc<AtomicUsize>,
    last_activity_ms: Arc<AtomicU64>,
    clock: Arc<dyn Clock>,
}

impl ActiveGuard {
    fn enter(active_conns: &Arc<AtomicUsize>, last_activity_ms: &Arc<AtomicU64>, clock: &Arc<dyn Clock>) -> Self {
        active_conns.fetch_add(1, Ordering::AcqRel);
        last_activity_ms.store(clock.now_ms(), Ordering::Release);
        Self {
            active_conns: Arc::clone(active_conns),
            last_activity_ms: Arc::clone(last_activity_ms),
            clock: Arc::clone(clock),
        }
    }
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.last_activity_ms.store(self.clock.now_ms(), Ordering::Release);
        self.active_conns.fetch_sub(1, Ordering::AcqRel);
    }
}

struct HttpHead {
    start_line: String,
    headers: Vec<(String, String)>,
}

async fn read_http_head<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
    max_headers: usize,
) -> Result<Option<HttpHead>, &'static str> {
    let mut total = 0usize;
    let mut start_line = String::new();
    let n = read_line_capped(reader, &mut start_line, max_bytes).await?;
    if n == 0 {
        return Ok(None);
    }
    total += n;
    let start_line = start_line.trim_end_matches(['\r', '\n']).to_string();
    if start_line.is_empty() {
        return Err("empty start line");
    }

    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        let remaining = max_bytes.saturating_sub(total);
        if remaining == 0 {
            return Err("headers too large");
        }
        let n = read_line_capped(reader, &mut line, remaining).await?;
        if n == 0 {
            return Err("unexpected EOF in headers");
        }
        total += n;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if headers.len() >= max_headers {
            return Err("too many headers");
        }
        let Some((name, value)) = trimmed.split_once(':') else {
            return Err("malformed header");
        };
        headers.push((name.trim().to_string(), value.trim().to_string()));
    }
    Ok(Some(HttpHead { start_line, headers }))
}

async fn read_line_capped<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    out: &mut String,
    limit: usize,
) -> Result<usize, &'static str> {
    let mut bytes = Vec::new();
    loop {
        let buf = reader.fill_buf().await.map_err(|_| "read error")?;
        if buf.is_empty() {
            break;
        }
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if bytes.len() + take > limit {
                return Err("line too long");
            }
            bytes.extend_from_slice(&buf[..take]);
            reader.consume(take);
            break;
        } else {
            let take = buf.len();
            if bytes.len() + take > limit {
                return Err("line too long");
            }
            bytes.extend_from_slice(buf);
            reader.consume(take);
        }
    }
    let len = bytes.len();
    let text = String::from_utf8(bytes).map_err(|_| "invalid utf-8 in header")?;
    out.push_str(&text);
    Ok(len)
}

async fn serve_connection(
    stream: TcpStream,
    proxy_port: u16,
    target: Target,
    active_conns: Arc<AtomicUsize>,
    last_activity_ms: Arc<AtomicU64>,
    clock: Arc<dyn Clock>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut client = BufReader::new(stream);
    loop {
        if *shutdown.borrow() {
            return;
        }
        let head = tokio::select! {
            res = tokio::time::timeout(KEEPALIVE_IDLE, read_http_head(&mut client, MAX_HEAD_BYTES, MAX_HEADERS)) => {
                match res {
                    Ok(Ok(Some(head))) => head,
                    Ok(Ok(None)) => return,
                    Ok(Err(_)) => {
                        let _ = write_simple_response(client.get_mut(), 400, "Bad Request", "text/plain; charset=utf-8", b"The request could not be read.", true).await;
                        return;
                    }
                    Err(_) => return,
                }
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    return;
                }
                continue;
            }
        };

        let _guard = ActiveGuard::enter(&active_conns, &last_activity_ms, &clock);

        let mut parts = head.start_line.split_whitespace();
        let (Some(method), Some(raw_target), Some(version)) = (parts.next(), parts.next(), parts.next()) else {
            let _ = write_simple_response(client.get_mut(), 400, "Bad Request", "text/plain; charset=utf-8", b"Malformed HTTP request line.", true).await;
            return;
        };
        if parts.next().is_some() || (!version.eq_ignore_ascii_case("HTTP/1.1") && !version.eq_ignore_ascii_case("HTTP/1.0")) {
            let _ = write_simple_response(client.get_mut(), 400, "Bad Request", "text/plain; charset=utf-8", b"Unsupported HTTP version.", true).await;
            return;
        }

        let Some(req_host) = valid_proxy_host(&head.headers, proxy_port) else {
            let _ = write_simple_response(
                client.get_mut(),
                421,
                "Misdirected Request",
                "text/plain; charset=utf-8",
                b"This preview proxy only accepts requests for its own local address.",
                true,
            )
            .await;
            return;
        };

        let client_wants_close = version.eq_ignore_ascii_case("HTTP/1.0")
            || has_connection_token(&head.headers, "close");

        let req_target = normalize_request_target(raw_target);
        let path_only = req_target.split('?').next().unwrap_or(&req_target);

        if path_only == SCRIPT_PATH && (method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD")) {
            let body = if method.eq_ignore_ascii_case("HEAD") { &[][..] } else { SCRIPT_BODY.as_bytes() };
            let conn = if client_wants_close { "close" } else { "keep-alive" };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/javascript; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: {conn}\r\n\r\n",
                SCRIPT_BODY.len()
            );
            if client.get_mut().write_all(resp.as_bytes()).await.is_err()
                || (!body.is_empty() && client.get_mut().write_all(body).await.is_err())
                || client.get_mut().flush().await.is_err()
            {
                return;
            }
            if client_wants_close {
                return;
            }
            continue;
        }

        let upgrade_header = header_value(&head.headers, "upgrade").map(str::to_string);
        let is_upgrade = has_connection_token(&head.headers, "upgrade") && upgrade_header.is_some();
        let req_chunked = has_chunked_te(&head.headers);
        let req_content_length = match parse_content_length(&head.headers) {
            Ok(v) => v,
            Err(_) => {
                let _ = write_simple_response(client.get_mut(), 400, "Bad Request", "text/plain; charset=utf-8", b"Invalid Content-Length header.", true).await;
                return;
            }
        };

        let upstream_stream = match dial_target(&target.dial).await {
            Ok(s) => s,
            Err(_) => {
                let page = bad_gateway_page(&target.origin_header);
                let _ = write_simple_response(
                    client.get_mut(),
                    502,
                    "Bad Gateway",
                    "text/html; charset=utf-8",
                    page.as_bytes(),
                    true,
                )
                .await;
                return;
            }
        };
        let _ = upstream_stream.set_nodelay(true);
        let mut upstream = BufReader::new(upstream_stream);

        let is_nav = is_navigation(&head.headers);
        let out_head = build_upstream_request_head(
            method,
            &req_target,
            &head.headers,
            proxy_port,
            &target,
            is_nav,
            is_upgrade,
            upgrade_header.as_deref(),
            req_chunked,
        );
        if upstream.get_mut().write_all(out_head.as_bytes()).await.is_err()
            || upstream.get_mut().flush().await.is_err()
        {
            let page = bad_gateway_page(&target.origin_header);
            let _ = write_simple_response(
                client.get_mut(),
                502,
                "Bad Gateway",
                "text/html; charset=utf-8",
                page.as_bytes(),
                true,
            )
            .await;
            return;
        }

        if !is_upgrade {
            let body_ok = if req_chunked {
                stream_chunked(&mut client, upstream.get_mut()).await.is_ok()
            } else if let Some(len) = req_content_length {
                stream_fixed(&mut client, upstream.get_mut(), len).await.is_ok()
            } else {
                true
            };
            if !body_ok {
                return;
            }
        }

        // Read upstream response head, forwarding any interim 1xx (other than 101).
        let (status, reason, resp_headers) = loop {
            let Ok(Some(resp_head)) = read_http_head(&mut upstream, MAX_HEAD_BYTES, MAX_HEADERS).await else {
                let page = bad_gateway_page(&target.origin_header);
                let _ = write_simple_response(
                    client.get_mut(),
                    502,
                    "Bad Gateway",
                    "text/html; charset=utf-8",
                    page.as_bytes(),
                    true,
                )
                .await;
                return;
            };
            let Some((status, reason)) = parse_status_line(&resp_head.start_line) else {
                let page = bad_gateway_page(&target.origin_header);
                let _ = write_simple_response(
                    client.get_mut(),
                    502,
                    "Bad Gateway",
                    "text/html; charset=utf-8",
                    page.as_bytes(),
                    true,
                )
                .await;
                return;
            };
            if (100..200).contains(&status) && status != 101 {
                let mut interim = format!("HTTP/1.1 {status} {reason}\r\n");
                for (k, v) in &resp_head.headers {
                    interim.push_str(k);
                    interim.push_str(": ");
                    interim.push_str(v);
                    interim.push_str("\r\n");
                }
                interim.push_str("\r\n");
                if client.get_mut().write_all(interim.as_bytes()).await.is_err()
                    || client.get_mut().flush().await.is_err()
                {
                    return;
                }
                continue;
            }
            break (status, reason, resp_head.headers);
        };

        let proxy_origin = format!("http://{req_host}");

        // WebSocket / Upgrade tunnel.
        if status == 101 {
            let mut out = format!("HTTP/1.1 101 {reason}\r\n");
            for (k, v) in &resp_headers {
                if k.eq_ignore_ascii_case("location") {
                    let rewritten = rewrite_location(v, &target, &proxy_origin);
                    out.push_str(k);
                    out.push_str(": ");
                    out.push_str(&rewritten);
                    out.push_str("\r\n");
                } else {
                    out.push_str(k);
                    out.push_str(": ");
                    out.push_str(v);
                    out.push_str("\r\n");
                }
            }
            out.push_str("\r\n");
            if client.get_mut().write_all(out.as_bytes()).await.is_err()
                || client.get_mut().flush().await.is_err()
            {
                return;
            }

            let client_buf = client.buffer().to_vec();
            let upstream_buf = upstream.buffer().to_vec();
            let mut client_raw = client.into_inner();
            let mut upstream_raw = upstream.into_inner();

            if !client_buf.is_empty() && upstream_raw.write_all(&client_buf).await.is_err() {
                return;
            }
            if !upstream_buf.is_empty() && client_raw.write_all(&upstream_buf).await.is_err() {
                return;
            }
            let _ = upstream_raw.flush().await;
            let _ = client_raw.flush().await;

            tokio::select! {
                _ = tokio::io::copy_bidirectional(&mut client_raw, &mut upstream_raw) => {}
                _ = shutdown.changed() => {}
            }
            return;
        }

        let has_body = !method.eq_ignore_ascii_case("HEAD")
            && status != 204
            && status != 304
            && !(100..200).contains(&status);

        let content_type = header_value(&resp_headers, "content-type");
        let (is_html, charset_ok) = parse_html_content_type(content_type);
        let is_compressed = header_value(&resp_headers, "content-encoding")
            .is_some_and(|v| !v.trim().is_empty() && !v.trim().eq_ignore_ascii_case("identity"));
        let resp_chunked = has_chunked_te(&resp_headers);
        let resp_content_length = parse_content_length(&resp_headers).ok().flatten();

        // A piece of HTML the page fetched for itself is not a page and is left as it is.
        let whole_page = is_nav || header_value(&head.headers, "sec-fetch-dest").is_none();
        let try_inject = has_body
            && whole_page
            && is_html
            && (200..=599).contains(&status)
            && charset_ok
            && !is_compressed
            && resp_content_length.is_none_or(|n| n <= MAX_HTML_BYTES as u64);

        let filtered = filter_response_headers(&resp_headers, &target, &proxy_origin, is_html);

        if try_inject {
            let buffered = read_body_capped(
                &mut upstream,
                resp_chunked,
                resp_content_length,
                MAX_HTML_BYTES,
            )
            .await;
            match buffered {
                Ok(CappedBody::Complete(body)) => {
                    let injected = inject_script(&body);
                    let conn = if client_wants_close { "close" } else { "keep-alive" };
                    let mut out = format!("HTTP/1.1 {status} {reason}\r\n");
                    for (k, v) in &filtered {
                        if k.eq_ignore_ascii_case("content-length") || k.eq_ignore_ascii_case("transfer-encoding") {
                            continue;
                        }
                        out.push_str(k);
                        out.push_str(": ");
                        out.push_str(v);
                        out.push_str("\r\n");
                    }
                    out.push_str(&format!("Content-Length: {}\r\nConnection: {conn}\r\n\r\n", injected.len()));
                    if client.get_mut().write_all(out.as_bytes()).await.is_err()
                        || client.get_mut().write_all(&injected).await.is_err()
                        || client.get_mut().flush().await.is_err()
                    {
                        return;
                    }
                    if client_wants_close {
                        return;
                    }
                    continue;
                }
                Ok(CappedBody::Exceeded {
                    prefix,
                    remaining_chunked,
                    remaining_chunk_bytes,
                    remaining_fixed,
                }) => {
                    let mut out = format!("HTTP/1.1 {status} {reason}\r\n");
                    for (k, v) in &filtered {
                        if k.eq_ignore_ascii_case("content-length") || k.eq_ignore_ascii_case("transfer-encoding") {
                            continue;
                        }
                        out.push_str(k);
                        out.push_str(": ");
                        out.push_str(v);
                        out.push_str("\r\n");
                    }
                    out.push_str("Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n");
                    if client.get_mut().write_all(out.as_bytes()).await.is_err() {
                        return;
                    }
                    if write_chunk(client.get_mut(), &prefix).await.is_err() {
                        return;
                    }
                    if remaining_chunked {
                        if remaining_chunk_bytes > 0
                            && (stream_fixed_as_chunks(&mut upstream, client.get_mut(), remaining_chunk_bytes)
                                .await
                                .is_err()
                                || consume_crlf(&mut upstream).await.is_err())
                        {
                            return;
                        }
                        let _ = stream_decoded_as_chunks(&mut upstream, client.get_mut()).await;
                    } else if let Some(rem) = remaining_fixed {
                        let _ = stream_fixed_as_chunks(&mut upstream, client.get_mut(), rem).await;
                    } else {
                        let _ = stream_eof_as_chunks(&mut upstream, client.get_mut()).await;
                    }
                    let _ = client.get_mut().write_all(b"0\r\n\r\n").await;
                    let _ = client.get_mut().flush().await;
                    return;
                }
                Err(_) => return,
            }
        }

        // Streaming path (non-HTML, compressed HTML, non-UTF8 HTML, >8MB HTML, or bodyless).
        if !has_body {
            let conn = if client_wants_close { "close" } else { "keep-alive" };
            let mut out = format!("HTTP/1.1 {status} {reason}\r\n");
            for (k, v) in &filtered {
                if k.eq_ignore_ascii_case("transfer-encoding") {
                    continue;
                }
                out.push_str(k);
                out.push_str(": ");
                out.push_str(v);
                out.push_str("\r\n");
            }
            out.push_str(&format!("Connection: {conn}\r\n\r\n"));
            if client.get_mut().write_all(out.as_bytes()).await.is_err()
                || client.get_mut().flush().await.is_err()
            {
                return;
            }
            if client_wants_close {
                return;
            }
            continue;
        }

        if resp_chunked {
            let conn = if client_wants_close { "close" } else { "keep-alive" };
            let mut out = format!("HTTP/1.1 {status} {reason}\r\n");
            for (k, v) in &filtered {
                if k.eq_ignore_ascii_case("content-length") || k.eq_ignore_ascii_case("transfer-encoding") {
                    continue;
                }
                out.push_str(k);
                out.push_str(": ");
                out.push_str(v);
                out.push_str("\r\n");
            }
            out.push_str(&format!("Transfer-Encoding: chunked\r\nConnection: {conn}\r\n\r\n"));
            if client.get_mut().write_all(out.as_bytes()).await.is_err()
                || client.get_mut().flush().await.is_err()
            {
                return;
            }
            if stream_chunked(&mut upstream, client.get_mut()).await.is_err() {
                return;
            }
            if client_wants_close {
                return;
            }
            continue;
        }

        if let Some(len) = resp_content_length {
            let conn = if client_wants_close { "close" } else { "keep-alive" };
            let mut out = format!("HTTP/1.1 {status} {reason}\r\n");
            for (k, v) in &filtered {
                if k.eq_ignore_ascii_case("content-length") || k.eq_ignore_ascii_case("transfer-encoding") {
                    continue;
                }
                out.push_str(k);
                out.push_str(": ");
                out.push_str(v);
                out.push_str("\r\n");
            }
            out.push_str(&format!("Content-Length: {len}\r\nConnection: {conn}\r\n\r\n"));
            if client.get_mut().write_all(out.as_bytes()).await.is_err()
                || client.get_mut().flush().await.is_err()
            {
                return;
            }
            if stream_fixed(&mut upstream, client.get_mut(), len).await.is_err() {
                return;
            }
            if client_wants_close {
                return;
            }
            continue;
        }

        // Close-delimited body (including SSE without chunked encoding).
        let mut out = format!("HTTP/1.1 {status} {reason}\r\n");
        for (k, v) in &filtered {
            if k.eq_ignore_ascii_case("content-length") || k.eq_ignore_ascii_case("transfer-encoding") {
                continue;
            }
            out.push_str(k);
            out.push_str(": ");
            out.push_str(v);
            out.push_str("\r\n");
        }
        out.push_str("Connection: close\r\n\r\n");
        if client.get_mut().write_all(out.as_bytes()).await.is_err()
            || client.get_mut().flush().await.is_err()
        {
            return;
        }
        let _ = stream_eof(&mut upstream, client.get_mut()).await;
        return;
    }
}

async fn dial_target(addrs: &[SocketAddr]) -> std::io::Result<TcpStream> {
    let mut last_err = None;
    for addr in addrs {
        match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(err)) => last_err = Some(err),
            Err(_) => last_err = Some(std::io::Error::new(std::io::ErrorKind::TimedOut, "connect timeout")),
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "no address")))
}

async fn write_simple_response(
    writer: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
    close: bool,
) -> std::io::Result<()> {
    let conn = if close { "close" } else { "keep-alive" };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: {conn}\r\n\r\n",
        body.len()
    );
    writer.write_all(head.as_bytes()).await?;
    writer.write_all(body).await?;
    writer.flush().await
}

fn bad_gateway_page(target_origin: &str) -> String {
    let escaped = target_origin
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><script src=\"{SCRIPT_PATH}\"></script></head><body><p>The preview server at {escaped} is not answering; start it and reload.</p></body></html>"
    )
}

fn valid_proxy_host(headers: &[(String, String)], proxy_port: u16) -> Option<String> {
    let mut found: Option<&str> = None;
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("host") {
            if found.is_some() {
                return None;
            }
            found = Some(v.trim());
        }
    }
    let host = found?;
    let expected_ip = format!("127.0.0.1:{proxy_port}");
    let expected_local = format!("localhost:{proxy_port}");
    if host.eq_ignore_ascii_case(&expected_ip) || host.eq_ignore_ascii_case(&expected_local) {
        Some(host.to_ascii_lowercase())
    } else {
        None
    }
}

fn normalize_request_target(raw: &str) -> String {
    if let Ok(url) = Url::parse(raw) {
        let mut out = url.path().to_string();
        if let Some(q) = url.query() {
            out.push('?');
            out.push_str(q);
        }
        return out;
    }
    raw.to_string()
}

fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

fn has_connection_token(headers: &[(String, String)], token: &str) -> bool {
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("connection"))
        .flat_map(|(_, v)| v.split(','))
        .any(|part| part.trim().eq_ignore_ascii_case(token))
}

fn connection_listed_headers(headers: &[(String, String)]) -> Vec<String> {
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("connection"))
        .flat_map(|(_, v)| v.split(','))
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

fn is_hop_by_hop(name: &str, conn_listed: &[String]) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailers"
            | "transfer-encoding"
            | "upgrade"
    ) || conn_listed.iter().any(|h| h == &lower)
}

fn has_chunked_te(headers: &[(String, String)]) -> bool {
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("transfer-encoding"))
        .flat_map(|(_, v)| v.split(','))
        .any(|part| part.trim().eq_ignore_ascii_case("chunked"))
}

fn parse_content_length(headers: &[(String, String)]) -> Result<Option<u64>, ()> {
    let mut found: Option<u64> = None;
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("content-length") {
            let n: u64 = v.trim().parse().map_err(|_| ())?;
            if let Some(prev) = found
                && prev != n
            {
                return Err(());
            }
            found = Some(n);
        }
    }
    Ok(found)
}

fn is_navigation(headers: &[(String, String)]) -> bool {
    if let Some(dest) = header_value(headers, "sec-fetch-dest") {
        return ["document", "iframe", "frame"].iter().any(|page| dest.trim().eq_ignore_ascii_case(page));
    }
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("accept"))
        .any(|(_, v)| v.to_ascii_lowercase().contains("text/html"))
}

fn rewrite_origin(val: &str, proxy_port: u16, target: &Target) -> String {
    let trimmed = val.trim();
    let ip_origin = format!("http://127.0.0.1:{proxy_port}");
    let local_origin = format!("http://localhost:{proxy_port}");
    if trimmed.eq_ignore_ascii_case(&ip_origin) || trimmed.eq_ignore_ascii_case(&local_origin) {
        target.origin_header.clone()
    } else {
        val.to_string()
    }
}

fn rewrite_origin_prefix(val: &str, prefix: &str, replacement: &str) -> Option<String> {
    if val.len() < prefix.len() {
        return None;
    }
    if !val.get(..prefix.len())?.eq_ignore_ascii_case(prefix) {
        return None;
    }
    let rest = &val[prefix.len()..];
    if rest.is_empty() || rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('#') {
        Some(format!("{replacement}{rest}"))
    } else {
        None
    }
}

fn rewrite_referer(val: &str, proxy_port: u16, target: &Target) -> String {
    let trimmed = val.trim();
    let ip_origin = format!("http://127.0.0.1:{proxy_port}");
    let local_origin = format!("http://localhost:{proxy_port}");
    if let Some(rewritten) = rewrite_origin_prefix(trimmed, &ip_origin, &target.origin_header) {
        return rewritten;
    }
    if let Some(rewritten) = rewrite_origin_prefix(trimmed, &local_origin, &target.origin_header) {
        return rewritten;
    }
    val.to_string()
}

/// Every name of this computer with the target's port is the target: a server opened as
/// `localhost` may well send the browser on to `127.0.0.1`.
fn rewrite_location(val: &str, target: &Target, proxy_origin: &str) -> String {
    let trimmed = val.trim();
    if let Some(rewritten) = rewrite_origin_prefix(trimmed, &target.origin_header, proxy_origin) {
        return rewritten;
    }
    let port = target.dial.first().map_or(80, SocketAddr::port);
    for name in ["localhost", "127.0.0.1", "[::1]", "0.0.0.0"] {
        if let Some(rewritten) = rewrite_origin_prefix(trimmed, &format!("http://{name}:{port}"), proxy_origin) {
            return rewritten;
        }
    }
    val.to_string()
}

#[allow(clippy::too_many_arguments)]
fn build_upstream_request_head(
    method: &str,
    req_target: &str,
    headers: &[(String, String)],
    proxy_port: u16,
    target: &Target,
    is_nav: bool,
    is_upgrade: bool,
    upgrade_val: Option<&str>,
    req_chunked: bool,
) -> String {
    let conn_listed = connection_listed_headers(headers);
    let mut out = format!("{method} {req_target} HTTP/1.1\r\nHost: {}\r\n", target.host_header);
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("host") {
            continue;
        }
        if is_hop_by_hop(k, &conn_listed) {
            continue;
        }
        if req_chunked && k.eq_ignore_ascii_case("content-length") {
            continue;
        }
        if is_nav && k.eq_ignore_ascii_case("accept-encoding") {
            continue;
        }
        let value = if k.eq_ignore_ascii_case("origin") {
            rewrite_origin(v, proxy_port, target)
        } else if k.eq_ignore_ascii_case("referer") {
            rewrite_referer(v, proxy_port, target)
        } else {
            v.clone()
        };
        out.push_str(k);
        out.push_str(": ");
        out.push_str(&value);
        out.push_str("\r\n");
    }
    if is_nav {
        out.push_str("Accept-Encoding: identity\r\n");
    }
    if req_chunked && !is_upgrade {
        out.push_str("Transfer-Encoding: chunked\r\n");
    }
    if is_upgrade {
        out.push_str("Connection: Upgrade\r\n");
        if let Some(u) = upgrade_val {
            out.push_str("Upgrade: ");
            out.push_str(u);
            out.push_str("\r\n");
        }
    } else {
        out.push_str("Connection: close\r\n");
    }
    out.push_str("\r\n");
    out
}

fn filter_response_headers(
    headers: &[(String, String)],
    target: &Target,
    proxy_origin: &str,
    is_html: bool,
) -> Vec<(String, String)> {
    let conn_listed = connection_listed_headers(headers);
    let mut out = Vec::with_capacity(headers.len());
    for (k, v) in headers {
        if is_hop_by_hop(k, &conn_listed) {
            continue;
        }
        if is_html
            && (k.eq_ignore_ascii_case("x-frame-options")
                || k.eq_ignore_ascii_case("content-security-policy")
                || k.eq_ignore_ascii_case("content-security-policy-report-only"))
        {
            continue;
        }
        let value = if k.eq_ignore_ascii_case("location") {
            rewrite_location(v, target, proxy_origin)
        } else {
            v.clone()
        };
        out.push((k.clone(), value));
    }
    out
}

fn parse_status_line(line: &str) -> Option<(u16, String)> {
    let mut parts = line.splitn(3, ' ');
    let version = parts.next()?;
    if !version.starts_with("HTTP/") {
        return None;
    }
    let status: u16 = parts.next()?.parse().ok()?;
    let reason = parts.next().unwrap_or("").to_string();
    Some((status, reason))
}

/// Returns `(is_html, charset_is_utf8_or_none)`.
fn parse_html_content_type(content_type: Option<&str>) -> (bool, bool) {
    let Some(ct) = content_type else {
        return (false, false);
    };
    let mut parts = ct.split(';');
    let Some(media) = parts.next() else {
        return (false, false);
    };
    if !media.trim().eq_ignore_ascii_case("text/html") {
        return (false, false);
    }
    for param in parts {
        if let Some((k, v)) = param.split_once('=')
            && k.trim().eq_ignore_ascii_case("charset")
        {
            let val = v.trim().trim_matches(['"', '\'']).trim();
            let ok = val.is_empty() || val.eq_ignore_ascii_case("utf-8") || val.eq_ignore_ascii_case("utf8");
            return (true, ok);
        }
    }
    (true, true)
}

/// Inject `<script src="/__taskmaster_look.js"></script>` right after `<head...>`,
/// else before the first `<script`, else at the front.
pub fn inject_script(html: &[u8]) -> Vec<u8> {
    let pos = find_inject_offset(html);
    let mut out = Vec::with_capacity(html.len() + SCRIPT_TAG.len());
    out.extend_from_slice(&html[..pos]);
    out.extend_from_slice(SCRIPT_TAG);
    out.extend_from_slice(&html[pos..]);
    out
}

fn find_inject_offset(html: &[u8]) -> usize {
    let mut first_script: Option<usize> = None;
    let mut i = 0;
    while i < html.len() {
        if html[i] != b'<' {
            i += 1;
            continue;
        }
        if html[i..].starts_with(b"<!--") {
            if let Some(end) = find_subslice(&html[i + 4..], b"-->") {
                i = i + 4 + end + 3;
                continue;
            }
            break;
        }
        if matches_tag_name(&html[i + 1..], b"head")
            && let Some(gt) = find_tag_end(html, i + 5)
        {
            return gt + 1;
        }
        if first_script.is_none() && matches_tag_name(&html[i + 1..], b"script") {
            first_script = Some(i);
        }
        i += 1;
    }
    first_script.unwrap_or(0)
}

fn matches_tag_name(after_lt: &[u8], name: &[u8]) -> bool {
    if after_lt.len() < name.len() {
        return false;
    }
    if !after_lt[..name.len()].eq_ignore_ascii_case(name) {
        return false;
    }
    matches!(
        after_lt.get(name.len()),
        Some(&b'>') | Some(&b'/') | Some(&b' ') | Some(&b'\t') | Some(&b'\r') | Some(&b'\n') | Some(&0x0c)
    )
}

fn find_tag_end(html: &[u8], mut i: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    while i < html.len() {
        let b = html[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(i),
            None => {}
        }
        i += 1;
    }
    None
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

enum CappedBody {
    Complete(Vec<u8>),
    Exceeded {
        prefix: Vec<u8>,
        remaining_chunked: bool,
        remaining_chunk_bytes: u64,
        remaining_fixed: Option<u64>,
    },
}

async fn read_body_capped<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    chunked: bool,
    content_length: Option<u64>,
    limit: usize,
) -> std::io::Result<CappedBody> {
    let mut out = Vec::new();
    if chunked {
        loop {
            let mut size_line = String::new();
            let n = reader.read_line(&mut size_line).await?;
            if n == 0 {
                return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "eof in chunk size"));
            }
            let size_hex = size_line.split(';').next().unwrap_or("").trim();
            let chunk_size = u64::from_str_radix(size_hex, 16)
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "bad chunk size"))?;
            if chunk_size == 0 {
                // Consume trailers until blank line.
                loop {
                    let mut trailer = String::new();
                    let tn = reader.read_line(&mut trailer).await?;
                    if tn == 0 || trailer == "\r\n" || trailer == "\n" {
                        break;
                    }
                }
                return Ok(CappedBody::Complete(out));
            }
            if (out.len() as u64).saturating_add(chunk_size) > limit as u64 {
                return Ok(CappedBody::Exceeded {
                    prefix: out,
                    remaining_chunked: true,
                    remaining_chunk_bytes: chunk_size,
                    remaining_fixed: None,
                });
            }
            let start = out.len();
            out.resize(start + chunk_size as usize, 0);
            reader.read_exact(&mut out[start..]).await?;
            consume_crlf(reader).await?;
        }
    }

    if let Some(len) = content_length {
        let len_usize = len as usize;
        out.resize(len_usize, 0);
        reader.read_exact(&mut out).await?;
        return Ok(CappedBody::Complete(out));
    }

    // Close-delimited body: read up to limit + 1.
    let mut buf = [0u8; STREAM_CHUNK];
    loop {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            return Ok(CappedBody::Complete(out));
        }
        out.extend_from_slice(&buf[..n]);
        if out.len() > limit {
            return Ok(CappedBody::Exceeded {
                prefix: out,
                remaining_chunked: false,
                remaining_chunk_bytes: 0,
                remaining_fixed: None,
            });
        }
    }
}

async fn consume_crlf<R: tokio::io::AsyncBufRead + Unpin>(reader: &mut R) -> std::io::Result<()> {
    let mut crlf = [0u8; 2];
    reader.read_exact(&mut crlf).await?;
    Ok(())
}

async fn stream_fixed<R: tokio::io::AsyncRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    reader: &mut R,
    writer: &mut W,
    mut remaining: u64,
) -> std::io::Result<()> {
    let mut buf = [0u8; STREAM_CHUNK];
    while remaining > 0 {
        let to_read = (remaining as usize).min(buf.len());
        let n = reader.read(&mut buf[..to_read]).await?;
        if n == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "eof in fixed body"));
        }
        writer.write_all(&buf[..n]).await?;
        writer.flush().await?;
        remaining -= n as u64;
    }
    Ok(())
}

async fn stream_eof<R: tokio::io::AsyncRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    reader: &mut R,
    writer: &mut W,
) -> std::io::Result<()> {
    let mut buf = [0u8; STREAM_CHUNK];
    loop {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        writer.write_all(&buf[..n]).await?;
        writer.flush().await?;
    }
}

async fn stream_chunked<R: tokio::io::AsyncBufRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    reader: &mut R,
    writer: &mut W,
) -> std::io::Result<()> {
    let mut buf = [0u8; STREAM_CHUNK];
    loop {
        let mut size_line = String::new();
        let n = reader.read_line(&mut size_line).await?;
        if n == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "eof in chunk size"));
        }
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let mut chunk_size = u64::from_str_radix(size_hex, 16)
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "bad chunk size"))?;
        if chunk_size == 0 {
            writer.write_all(b"0\r\n").await?;
            loop {
                let mut trailer = String::new();
                let tn = reader.read_line(&mut trailer).await?;
                if tn == 0 || trailer == "\r\n" || trailer == "\n" {
                    writer.write_all(b"\r\n").await?;
                    writer.flush().await?;
                    return Ok(());
                }
                writer.write_all(trailer.as_bytes()).await?;
            }
        }
        let header = format!("{chunk_size:x}\r\n");
        writer.write_all(header.as_bytes()).await?;
        while chunk_size > 0 {
            let to_read = (chunk_size as usize).min(buf.len());
            let rn = reader.read(&mut buf[..to_read]).await?;
            if rn == 0 {
                return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "eof in chunk payload"));
            }
            writer.write_all(&buf[..rn]).await?;
            writer.flush().await?;
            chunk_size -= rn as u64;
        }
        consume_crlf(reader).await?;
        writer.write_all(b"\r\n").await?;
        writer.flush().await?;
    }
}

async fn write_chunk<W: tokio::io::AsyncWrite + Unpin>(writer: &mut W, data: &[u8]) -> std::io::Result<()> {
    if data.is_empty() {
        return Ok(());
    }
    let head = format!("{:x}\r\n", data.len());
    writer.write_all(head.as_bytes()).await?;
    writer.write_all(data).await?;
    writer.write_all(b"\r\n").await?;
    writer.flush().await
}

async fn stream_decoded_as_chunks<R: tokio::io::AsyncBufRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    reader: &mut R,
    writer: &mut W,
) -> std::io::Result<()> {
    let mut buf = [0u8; STREAM_CHUNK];
    loop {
        let mut size_line = String::new();
        let n = reader.read_line(&mut size_line).await?;
        if n == 0 {
            return Ok(());
        }
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let mut chunk_size = u64::from_str_radix(size_hex, 16)
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "bad chunk size"))?;
        if chunk_size == 0 {
            loop {
                let mut trailer = String::new();
                let tn = reader.read_line(&mut trailer).await?;
                if tn == 0 || trailer == "\r\n" || trailer == "\n" {
                    return Ok(());
                }
            }
        }
        while chunk_size > 0 {
            let to_read = (chunk_size as usize).min(buf.len());
            let rn = reader.read(&mut buf[..to_read]).await?;
            if rn == 0 {
                return Ok(());
            }
            write_chunk(writer, &buf[..rn]).await?;
            chunk_size -= rn as u64;
        }
        consume_crlf(reader).await?;
    }
}

async fn stream_fixed_as_chunks<R: tokio::io::AsyncRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    reader: &mut R,
    writer: &mut W,
    mut remaining: u64,
) -> std::io::Result<()> {
    let mut buf = [0u8; STREAM_CHUNK];
    while remaining > 0 {
        let to_read = (remaining as usize).min(buf.len());
        let n = reader.read(&mut buf[..to_read]).await?;
        if n == 0 {
            return Ok(());
        }
        write_chunk(writer, &buf[..n]).await?;
        remaining -= n as u64;
    }
    Ok(())
}

async fn stream_eof_as_chunks<R: tokio::io::AsyncRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    reader: &mut R,
    writer: &mut W,
) -> std::io::Result<()> {
    let mut buf = [0u8; STREAM_CHUNK];
    loop {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        write_chunk(writer, &buf[..n]).await?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio::sync::mpsc;
    use tokio_tungstenite::tungstenite::Message;

    struct FakeClock(AtomicU64);

    impl FakeClock {
        fn new() -> Self {
            Self(AtomicU64::new(0))
        }
        fn advance(&self, d: Duration) {
            self.0.fetch_add(d.as_millis() as u64, Ordering::AcqRel);
        }
    }

    impl Clock for FakeClock {
        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::Acquire)
        }
    }

    async fn raw_http(port: u16, req: &str) -> String {
        let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
        s.write_all(req.as_bytes()).await.unwrap();
        s.flush().await.unwrap();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).await.unwrap();
        String::from_utf8_lossy(&buf).to_string()
    }

    #[tokio::test]
    async fn injects_in_three_places_and_fixes_content_length_and_strips_csp() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let target_port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { break };
                tokio::spawn(async move {
                    let mut r = BufReader::new(stream);
                    let Ok(Some(head)) = read_http_head(&mut r, MAX_HEAD_BYTES, MAX_HEADERS).await else { return };
                    let path = head.start_line.split_whitespace().nth(1).unwrap_or("/");
                    let (ct, body) = match path {
                        "/head" => ("text/html; charset=utf-8", "<!doctype html><html><HEAD lang=\"en\"><title>T</title></HEAD><body>hi</body></html>"),
                        "/script" => ("text/html", "<html><header>x</header><script src=\"/a.js\"></script></html>"),
                        "/bare" => ("text/html", "<p>hello</p>"),
                        "/latin" => ("text/html; charset=iso-8859-1", "<html><head></head><body>caf\u{00e9}</body></html>"),
                        "/asset" => ("application/javascript", "console.log(1);"),
                        _ => ("text/plain", "ok"),
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nX-Frame-Options: DENY\r\nContent-Security-Policy: default-src 'none'\r\nContent-Security-Policy-Report-Only: default-src 'none'\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = r.get_mut().write_all(resp.as_bytes()).await;
                    let _ = r.get_mut().flush().await;
                });
            }
        });

        let look = Look::new();
        let opened = look.open("t1", &format!("http://127.0.0.1:{target_port}/head"), &[]).await.unwrap();
        let p = opened.port;

        // 1. After <head...>
        let r1 = raw_http(p, &format!("GET /head HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nConnection: close\r\n\r\n")).await;
        let (h1, b1) = r1.split_once("\r\n\r\n").unwrap();
        assert_eq!(b1, "<!doctype html><html><HEAD lang=\"en\"><script src=\"/__taskmaster_look.js\"></script><title>T</title></HEAD><body>hi</body></html>");
        assert!(h1.contains(&format!("Content-Length: {}", b1.len())));
        assert!(!h1.to_ascii_lowercase().contains("x-frame-options"));
        assert!(!h1.to_ascii_lowercase().contains("content-security-policy"));

        // 2. Before first <script (ignoring <header>)
        let r2 = raw_http(p, &format!("GET /script HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nConnection: close\r\n\r\n")).await;
        let (h2, b2) = r2.split_once("\r\n\r\n").unwrap();
        assert_eq!(b2, "<html><header>x</header><script src=\"/__taskmaster_look.js\"></script><script src=\"/a.js\"></script></html>");
        assert!(h2.contains(&format!("Content-Length: {}", b2.len())));

        // 3. At the front when neither <head> nor <script>
        let r3 = raw_http(p, &format!("GET /bare HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nConnection: close\r\n\r\n")).await;
        let (h3, b3) = r3.split_once("\r\n\r\n").unwrap();
        assert_eq!(b3, "<script src=\"/__taskmaster_look.js\"></script><p>hello</p>");
        assert!(h3.contains(&format!("Content-Length: {}", b3.len())));

        // Non-UTF-8 HTML is left untouched
        let r4 = raw_http(p, &format!("GET /latin HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nConnection: close\r\n\r\n")).await;
        let (_, b4) = r4.split_once("\r\n\r\n").unwrap();
        assert!(!b4.contains(SCRIPT_PATH));

        // Non-HTML keeps X-Frame-Options and CSP
        let r5 = raw_http(p, &format!("GET /asset HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nConnection: close\r\n\r\n")).await;
        let (h5, b5) = r5.split_once("\r\n\r\n").unwrap();
        assert_eq!(b5, "console.log(1);");
        assert!(h5.to_ascii_lowercase().contains("x-frame-options: deny"));
        assert!(h5.to_ascii_lowercase().contains("content-security-policy:"));

        // Script endpoint serves look.js with cache-control: no-store
        let r6 = raw_http(p, &format!("GET {SCRIPT_PATH} HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nConnection: close\r\n\r\n")).await;
        let (h6, b6) = r6.split_once("\r\n\r\n").unwrap();
        assert!(h6.starts_with("HTTP/1.1 200 OK"));
        assert!(h6.to_ascii_lowercase().contains("cache-control: no-store"));
        assert_eq!(b6, SCRIPT_BODY);
    }

    #[tokio::test]
    async fn chunked_stream_arrives_piece_by_piece() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let target_port = listener.local_addr().unwrap().port();
        let (gate_tx, mut gate_rx) = mpsc::channel::<()>(1);

        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut r = BufReader::new(&mut s);
            let _ = read_http_head(&mut r, MAX_HEAD_BYTES, MAX_HEADERS).await;
            let s = r.into_inner();
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n")
                .await
                .unwrap();
            s.write_all(b"b\r\ndata: one\n\n\r\n").await.unwrap();
            s.flush().await.unwrap();
            // Wait until test confirms piece 1 arrived before sending piece 2.
            let _ = gate_rx.recv().await;
            s.write_all(b"b\r\ndata: two\n\n\r\n0\r\n\r\n").await.unwrap();
            s.flush().await.unwrap();
        });

        let look = Look::new();
        let opened = look.open("t1", &format!("http://127.0.0.1:{target_port}/events"), &[]).await.unwrap();
        let p = opened.port;

        let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, p)).await.unwrap();
        client
            .write_all(format!("GET /events HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nConnection: close\r\n\r\n").as_bytes())
            .await
            .unwrap();
        client.flush().await.unwrap();

        let mut got = String::new();
        let mut buf = [0u8; 512];
        tokio::time::timeout(Duration::from_secs(2), async {
            while !got.contains("data: one") {
                let n = client.read(&mut buf).await.unwrap();
                assert!(n > 0);
                got.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        })
        .await
        .expect("first chunk must arrive before second chunk is sent");

        assert!(!got.contains("data: two"));
        gate_tx.send(()).await.unwrap();

        tokio::time::timeout(Duration::from_secs(2), async {
            while !got.contains("data: two") {
                let n = client.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                got.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        })
        .await
        .expect("second chunk must arrive");
        assert!(got.contains("data: two"));
    }

    #[tokio::test]
    async fn websocket_upgrade_echoes() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let target_port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            while let Some(Ok(msg)) = ws.next().await {
                if msg.is_text() || msg.is_binary() {
                    ws.send(msg).await.unwrap();
                } else if msg.is_close() {
                    break;
                }
            }
        });

        let look = Look::new();
        let opened = look.open("t1", &format!("http://127.0.0.1:{target_port}/ws"), &[]).await.unwrap();
        let ws_url = format!("ws://127.0.0.1:{}/ws", opened.port);
        let (mut ws, resp) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        assert_eq!(resp.status().as_u16(), 101);
        ws.send(Message::Text("hot-reload-ping".into())).await.unwrap();
        let reply = ws.next().await.unwrap().unwrap();
        assert_eq!(reply, Message::Text("hot-reload-ping".into()));
        let _ = ws.close(None).await;
    }

    #[tokio::test]
    async fn rewrites_host_origin_referer_and_location_and_sets_identity_on_nav() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let target_port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { break };
                tokio::spawn(async move {
                    let mut r = BufReader::new(stream);
                    let Ok(Some(head)) = read_http_head(&mut r, MAX_HEAD_BYTES, MAX_HEADERS).await else { return };
                    let host = header_value(&head.headers, "host").unwrap_or("").to_string();
                    let origin = header_value(&head.headers, "origin").unwrap_or("").to_string();
                    let referer = header_value(&head.headers, "referer").unwrap_or("").to_string();
                    let ae = header_value(&head.headers, "accept-encoding").unwrap_or("").to_string();
                    let body = format!("host={host}\norigin={origin}\nreferer={referer}\nae={ae}");
                    let resp = format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://localhost:{target_port}/after?x=1\r\nSet-Cookie: sid=abc; Path=/\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = r.get_mut().write_all(resp.as_bytes()).await;
                    let _ = r.get_mut().flush().await;
                });
            }
        });

        let look = Look::new();
        let opened = look.open("t1", &format!("http://localhost:{target_port}/start"), &[]).await.unwrap();
        let p = opened.port;
        let req = format!(
            "POST /start HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nOrigin: http://127.0.0.1:{p}\r\nReferer: http://127.0.0.1:{p}/page?q=1\r\nAccept: text/html\r\nAccept-Encoding: gzip, br\r\nConnection: close\r\n\r\n"
        );
        let resp = raw_http(p, &req).await;
        let (h, b) = resp.split_once("\r\n\r\n").unwrap();
        assert!(h.contains(&format!("Location: http://127.0.0.1:{p}/after?x=1")));
        assert!(opened.url.starts_with(&format!("http://localhost:{p}/")), "the name stays, and the cookies with it");
        assert!(h.contains("Set-Cookie: sid=abc; Path=/"));
        assert!(b.contains(&format!("host=localhost:{target_port}")));
        assert!(b.contains(&format!("origin=http://localhost:{target_port}")));
        assert!(b.contains(&format!("referer=http://localhost:{target_port}/page?q=1")));
        assert!(b.contains("ae=identity"));
    }

    #[tokio::test]
    async fn foreign_host_gets_421_and_down_target_gets_502_with_script() {
        let dead = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let dead_port = dead.local_addr().unwrap().port();
        drop(dead);

        let look = Look::new();
        let opened = look.open("t1", &format!("http://127.0.0.1:{dead_port}/"), &[]).await.unwrap();
        let p = opened.port;

        let rebind = raw_http(p, &format!("GET / HTTP/1.1\r\nHost: evil.example:{p}\r\nConnection: close\r\n\r\n")).await;
        assert!(rebind.starts_with("HTTP/1.1 421 "));

        let down = raw_http(p, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nConnection: close\r\n\r\n")).await;
        let (h, b) = down.split_once("\r\n\r\n").unwrap();
        assert!(h.starts_with("HTTP/1.1 502 "));
        assert!(b.contains(&format!("<script src=\"{SCRIPT_PATH}\"></script>")));
    }

    #[tokio::test]
    async fn refuses_daemon_port_and_outside_hosts_and_reuses_same_port() {
        let look = Look::new();

        // Daemon port refused
        let err = look.open("t1", "http://localhost:4321/app", &[4321, 9999]).await.unwrap_err();
        assert!(err.contains("own port"));
        let err2 = look.open("t1", "http://127.0.0.1:9999/", &[4321, 9999]).await.unwrap_err();
        assert!(err2.contains("own port"));

        // Outside host and non-http refused
        assert!(look.open("t1", "http://example.com:80/", &[]).await.is_err());
        assert!(look.open("t1", "https://localhost:5173/", &[]).await.is_err());

        // Same thread + target origin returns same port and preserves path/query/fragment
        let a = look.open("t1", "http://localhost:5173/a?b#c", &[]).await.unwrap();
        let b = look.open("t1", "http://localhost:5173/other?x=2", &[]).await.unwrap();
        assert_eq!(a.port, b.port);
        assert_eq!(a.origin, format!("http://localhost:{}", a.port));
        assert_eq!(a.url, format!("http://localhost:{}/a?b#c", a.port));
        assert_eq!(b.url, format!("http://localhost:{}/other?x=2", a.port));

        // Different thread gets its own proxy
        let c = look.open("t2", "http://localhost:5173/a", &[]).await.unwrap();
        assert_ne!(a.port, c.port);

        // Thread deletion stops only that thread's proxy
        look.close_thread("t1");
        assert_eq!(look.count(), 1);
    }

    #[tokio::test]
    async fn idle_proxy_ends_when_clock_passes_timeout() {
        let clock = Arc::new(FakeClock::new());
        let look = Look::with_clock(
            Arc::clone(&clock) as Arc<dyn Clock>,
            Duration::from_secs(600),
            Duration::from_millis(10),
        );
        let opened = look.open("t1", "http://127.0.0.1:5173/", &[]).await.unwrap();
        assert_eq!(look.count(), 1);

        // Still alive before 10 minutes
        clock.advance(Duration::from_secs(599));
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(look.count(), 1);

        // Ends once 10 minutes have passed with no open connection
        clock.advance(Duration::from_secs(2));
        tokio::time::timeout(Duration::from_secs(1), async {
            while look.count() > 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("idle proxy should have been reaped");

        // Listener socket is closed
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, opened.port)).await.is_err());
    }

    #[tokio::test]
    async fn compressed_html_passes_unchanged_and_evicts_longest_idle_at_cap() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let target_port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let Ok((stream, _)) = listener.accept().await else { return };
            let mut r = BufReader::new(stream);
            let _ = read_http_head(&mut r, MAX_HEAD_BYTES, MAX_HEADERS).await;
            let body = b"fake-gzip-bytes";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Encoding: gzip\r\nX-Frame-Options: DENY\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = r.get_mut().write_all(resp.as_bytes()).await;
            let _ = r.get_mut().write_all(body).await;
            let _ = r.get_mut().flush().await;
        });

        let clock = Arc::new(FakeClock::new());
        let look = Look::with_clock(
            Arc::clone(&clock) as Arc<dyn Clock>,
            Duration::from_secs(600),
            Duration::from_secs(60),
        );
        let first = look.open("t0", &format!("http://127.0.0.1:{target_port}/"), &[]).await.unwrap();
        let resp = raw_http(
            first.port,
            &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n", first.port),
        )
        .await;
        let (h, b) = resp.split_once("\r\n\r\n").unwrap();
        assert_eq!(b, "fake-gzip-bytes");
        assert!(h.to_ascii_lowercase().contains("content-encoding: gzip"));
        assert!(!h.to_ascii_lowercase().contains("x-frame-options"));

        // Open 15 more proxies advancing the clock each time, then a 17th evicts t0 (idle longest).
        for i in 1..MAX_PROXIES {
            clock.advance(Duration::from_secs(1));
            look.open(&format!("t{i}"), &format!("http://127.0.0.1:{}/", 6000 + i), &[]).await.unwrap();
        }
        assert_eq!(look.count(), MAX_PROXIES);
        clock.advance(Duration::from_secs(1));
        look.open("t16", "http://127.0.0.1:6100/", &[]).await.unwrap();
        assert_eq!(look.count(), MAX_PROXIES);

        // First proxy (t0) was evicted and its listener closed.
        tokio::time::timeout(Duration::from_secs(1), async {
            while TcpStream::connect((Ipv4Addr::LOCALHOST, first.port)).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("evicted proxy should close its listener");
    }

    #[test]
    fn a_redirect_to_another_name_of_this_computer_stays_in_the_glass() {
        let (target, _) = parse_target("http://localhost:5173/", &[]).unwrap();
        let to = |v: &str| rewrite_location(v, &target, "http://localhost:9");
        assert_eq!(to("http://127.0.0.1:5173/in?x=1"), "http://localhost:9/in?x=1");
        assert_eq!(to("http://[::1]:5173"), "http://localhost:9");
        assert_eq!(to("http://127.0.0.1:51730/"), "http://127.0.0.1:51730/");
        assert_eq!(to("/in"), "/in");
        assert_eq!(to("https://example.com/"), "https://example.com/");
    }

    #[tokio::test]
    async fn html_a_page_fetches_for_itself_is_left_as_it_is() {
        let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = server.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((stream, _)) = server.accept().await {
                let mut reader = BufReader::new(stream);
                let _ = read_http_head(&mut reader, MAX_HEAD_BYTES, MAX_HEADERS).await;
                let _ = reader.get_mut().write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 9\r\n\r\n<li>1</li").await;
            }
        });
        let look = Look::new();
        let p = look.open("t1", &format!("http://localhost:{port}/"), &[]).await.unwrap().port;
        let ask = |dest: &str| format!("GET / HTTP/1.1\r\nHost: localhost:{p}\r\nSec-Fetch-Dest: {dest}\r\nAccept: text/html\r\nConnection: close\r\n\r\n");
        assert!(!raw_http(p, &ask("empty")).await.contains(SCRIPT_PATH));
        assert!(raw_http(p, &ask("iframe")).await.contains(SCRIPT_PATH));
    }
}
