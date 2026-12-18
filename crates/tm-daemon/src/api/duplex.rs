//! Paired direct and encrypted cloud audio. One process per conversation isolates voice history.
use std::{path::PathBuf, process::Stdio, time::Duration};

use axum::{body::Body, extract::Request, http::StatusCode, response::Response};
use futures_util::{SinkExt, StreamExt};
use hyper_util::rt::TokioIo;
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, process::Command, sync::Semaphore, time::timeout};
use tokio_tungstenite::{WebSocketStream, tungstenite::{
    Message, handshake::server::create_response_with_body,
    protocol::{Role, WebSocketConfig},
}};

use super::{ApiError, bearer, fail};

// One call × 12.5 frames/sec. 24 kHz mono signed PCM16, constant space per frame.
const FRAME: usize = 1920 * 2;
// Four 20 ms constant-rate Opus packets per 80 ms model tick.
const OPUS_FRAME: usize = 4 * 80;
static CALL: Semaphore = Semaphore::const_new(1);
mod relay;
pub(crate) use relay::start_cloud_call;
enum Socket {
    Direct(Box<WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>>),
    Cloud(Box<relay::Channel>),
}
impl Socket {
    async fn next(&mut self) -> Option<anyhow::Result<Message>> {
        match self {
            Self::Direct(ws) => ws.next().await.map(|m| m.map_err(Into::into)),
            Self::Cloud(channel) => Some(channel.receive().await),
        }
    }
    async fn send(&mut self, message: Message) -> anyhow::Result<()> {
        match self {
            Self::Direct(ws) => Ok(ws.send(message).await?),
            Self::Cloud(channel) => channel.send(message).await,
        }
    }
}


fn worker_dir() -> Result<PathBuf, ApiError> {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share")))
        .filter(|p| p.is_absolute()).map(|p| p.join("taskmaster/personaplex"))
        .filter(|p| p.join("tm-voice").is_file())
        .ok_or_else(|| fail(StatusCode::SERVICE_UNAVAILABLE, "Install the PersonaPlex worker on this computer."))
}

pub(super) async fn connect(mut req: Request) -> Result<Response, ApiError> {
    // The outer API guard authenticates and checks scope. Reject browser cookie upgrades.
    if bearer(req.headers()).is_none() || req.headers().contains_key("cookie") {
        return Err(fail(StatusCode::UNAUTHORIZED, "Pair the phone directly to use live audio."));
    }
    let opus = match req.headers().get("x-taskmaster-audio") {
        None => false,
        Some(value) if value == "opus-v1" => true,
        _ => return Err(fail(StatusCode::BAD_REQUEST, "Unsupported audio format.")),
    };
    let response = create_response_with_body(&req, Body::empty)
        .map_err(|_| fail(StatusCode::BAD_REQUEST, "Expected a WebSocket upgrade."))?;
    let dir = worker_dir()?;
    let permit = CALL.try_acquire().map_err(|_| fail(StatusCode::CONFLICT, "A voice call is already active."))?;
    let upgrade = hyper::upgrade::on(&mut req);
    tokio::spawn(async move {
        let _slot = permit;
        let Ok(Ok(io)) = timeout(Duration::from_secs(5), upgrade).await else { return };
        let limit = if opus { OPUS_FRAME } else { FRAME };
        let config = WebSocketConfig::default().max_message_size(Some(limit)).max_frame_size(Some(limit));
        let mut socket = Socket::Direct(Box::new(WebSocketStream::from_raw_socket(TokioIo::new(io), Role::Server, Some(config)).await));
        let result = conversation(&mut socket, dir, opus).await;
        if result.is_err() {
            let _ = timeout(Duration::from_secs(2), socket.send(Message::text("unavailable"))).await;
        }
        let _ = timeout(Duration::from_secs(2), socket.send(Message::Close(None))).await;
    });
    Ok(response)
}

struct Worker {
    child: tokio::process::Child,
    chat: tokio::sync::watch::Receiver<()>,
    _gpu: tokio::sync::RwLockWriteGuard<'static, ()>,
}

// Only unused workers can enter standby. Never recycle a conversation or its audio.
static NEXT: tokio::sync::Mutex<Option<Worker>> = tokio::sync::Mutex::const_new(None);

async fn launch(dir: &std::path::Path, opus: bool) -> anyhow::Result<Worker> {
    use crate::computer_team::{CHAT_REQUESTED, LOCAL_GPU};
    let mut chat = CHAT_REQUESTED.subscribe();
    let gpu = LOCAL_GPU.try_write()?;
    tokio::select! {
        _ = chat.changed() => anyhow::bail!("Local chat needs the GPU"),
        result = check_gpu() => result?,
    }
    let child = Command::new(dir.join("tm-voice")).current_dir(dir).args(opus.then_some("--opus"))
        .kill_on_drop(true).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    Ok(Worker { child, chat, _gpu: gpu })
}

pub(crate) fn prepare_next() -> Result<(), ApiError> {
    let dir = worker_dir()?;
    tokio::spawn(standby(dir));
    Ok(())
}

pub(super) async fn prepare(req: Request) -> Result<axum::Json<serde_json::Value>, ApiError> {
    if bearer(req.headers()).is_none() || req.headers().contains_key("cookie") {
        return Err(fail(StatusCode::UNAUTHORIZED, "Pair the phone to prepare voice."));
    }
    prepare_next()?;
    Ok(axum::Json(serde_json::json!({"ok": true})))
}

async fn standby(dir: PathBuf) {
    let mut slot = NEXT.lock().await;
    if slot.is_some() || CALL.available_permits() == 0 { return; }
    let Ok(worker) = launch(&dir, true).await else { return };
    let id = worker.child.id();
    let mut chat = worker.chat.clone();
    *slot = Some(worker);
    drop(slot);
    tokio::select! {
        _ = chat.changed() => {},
        _ = tokio::time::sleep(Duration::from_secs(45)) => {},
    }
    let mut slot = NEXT.lock().await;
    if slot.as_ref().is_some_and(|w| w.child.id() == id)
        && let Some(mut worker) = slot.take() {
        let _ = worker.child.kill().await;
    }
}

async fn conversation(socket: &mut Socket, dir: PathBuf, opus: bool) -> anyhow::Result<()> {
    let mut cached = NEXT.lock().await.take();
    if let Some(w) = &mut cached
        && (!opus || w.child.try_wait()?.is_some()) {
        let _ = w.child.kill().await;
        cached = None;
    }
    let mut worker = match cached {
        Some(worker) => worker,
        None => launch(&dir, opus).await?,
    };
    let mut spoke = false;
    let result = tokio::select! {
        _ = worker.chat.changed() => Err(anyhow::anyhow!("Local chat needs the GPU")),
        result = stream_audio(socket, &mut worker.child, opus, &mut spoke) => result,
    };
    timeout(Duration::from_secs(3), worker.child.kill()).await??;
    drop(worker);
    if opus && spoke && result.is_ok() {
        tokio::spawn(async move {
            // Let the outgoing call release its single-call permit first.
            tokio::time::sleep(Duration::from_millis(350)).await;
            standby(dir).await;
        });
    }
    result
}

async fn stream_audio(socket: &mut Socket, worker: &mut tokio::process::Child, opus: bool, spoke: &mut bool) -> anyhow::Result<()> {
    let mut input = worker.stdin.take().unwrap();
    let mut output = worker.stdout.take().unwrap();
    let mut ready = [0; 5];
    tokio::select! {
        result = timeout(Duration::from_secs(90), output.read_exact(&mut ready)) => { result??; },
        _ = socket.next() => return Ok(()),
    }
    anyhow::ensure!(&ready == if opus { b"OPUS1" } else { b"READY" });
    socket.send(Message::text(if opus { "opus-v1" } else { "ready" })).await?;
    let mut reply = vec![0; if opus { OPUS_FRAME } else { FRAME }];
    loop {
        match timeout(Duration::from_secs(10), socket.next()).await? {
            Some(Ok(Message::Binary(data))) if data.len() == reply.len() => {
                timeout(Duration::from_secs(3), async {
                    input.write_all(&data).await?;
                    output.read_exact(&mut reply).await?;
                    socket.send(Message::Binary(reply.clone().into())).await?;
                    *spoke = true;
                    Ok::<_, anyhow::Error>(())
                }).await??;
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            _ => return Ok(()),
        }
    }
}

// The installed quantized worker peaked at 5.7 GiB. Leave room for startup buffers.
fn has_headroom(report: &[u8]) -> bool {
    std::str::from_utf8(report).ok()
        .and_then(|s| s.lines().next())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .is_some_and(|mib| mib >= 6144)
}

async fn check_gpu() -> anyhow::Result<()> {
    let mut probe = Command::new("nvidia-smi");
    probe.args(["--query-gpu=memory.free", "--format=csv,noheader,nounits"])
        .kill_on_drop(true);
    match timeout(Duration::from_secs(3), probe.output()).await? {
        // Other backends do their own allocation checks.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => {
            let output = result?;
            anyhow::ensure!(output.status.success() && has_headroom(&output.stdout));
            Ok(())
        }
    }
}

#[test]
fn personaplex_requires_headroom_on_the_first_gpu() {
    assert!(has_headroom(b" 6144\n"));
    assert!(!has_headroom(b"6143\n8192\n"));
    assert!(!has_headroom(b"3020\n"));
    assert!(!has_headroom(b"N/A\n"));
    assert!(!has_headroom(b""));
}
