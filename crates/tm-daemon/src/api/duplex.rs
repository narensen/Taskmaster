//! Direct paired audio only. One process per conversation isolates voice history.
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
static CALL: Semaphore = Semaphore::const_new(1);
type Socket = WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>;

pub(super) async fn connect(mut req: Request) -> Result<Response, ApiError> {
    // The outer API guard authenticates and checks scope. Reject browser cookie upgrades.
    if bearer(req.headers()).is_none() || req.headers().contains_key("cookie") {
        return Err(fail(StatusCode::UNAUTHORIZED, "Pair the phone directly to use live audio."));
    }
    let response = create_response_with_body(&req, Body::empty)
        .map_err(|_| fail(StatusCode::BAD_REQUEST, "Expected a WebSocket upgrade."))?;
    let dir = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share")))
        .filter(|p| p.is_absolute()).map(|p| p.join("taskmaster/personaplex"))
        .filter(|p| p.join("tm-voice").is_file())
        .ok_or_else(|| fail(StatusCode::SERVICE_UNAVAILABLE, "Install the PersonaPlex worker on this computer."))?;
    let permit = CALL.try_acquire().map_err(|_| fail(StatusCode::CONFLICT, "A voice call is already active."))?;
    let upgrade = hyper::upgrade::on(&mut req);
    tokio::spawn(async move {
        let _slot = permit;
        let Ok(Ok(io)) = timeout(Duration::from_secs(5), upgrade).await else { return };
        let config = WebSocketConfig::default().max_message_size(Some(FRAME)).max_frame_size(Some(FRAME));
        let mut socket = WebSocketStream::from_raw_socket(TokioIo::new(io), Role::Server, Some(config)).await;
        let result = conversation(&mut socket, dir).await;
        if result.is_err() {
            let _ = timeout(Duration::from_secs(2), socket.send(Message::text("unavailable"))).await;
        }
        let _ = timeout(Duration::from_secs(2), socket.close(None)).await;
    });
    Ok(response)
}

async fn conversation(socket: &mut Socket, dir: PathBuf) -> anyhow::Result<()> {
    let mut worker = Command::new(dir.join("tm-voice")).current_dir(dir)
        .kill_on_drop(true).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut input = worker.stdin.take().unwrap();
    let mut output = worker.stdout.take().unwrap();
    let mut ready = [0; 5];
    tokio::select! {
        result = timeout(Duration::from_secs(90), output.read_exact(&mut ready)) => { result??; },
        _ = socket.next() => return Ok(()),
    }
    anyhow::ensure!(&ready == b"READY");
    socket.send(Message::text("ready")).await?;
    let mut pcm = [0; FRAME];
    loop {
        match timeout(Duration::from_secs(10), socket.next()).await? {
            Some(Ok(Message::Binary(data))) if data.len() == FRAME => {
                timeout(Duration::from_secs(3), async {
                    input.write_all(&data).await?;
                    output.read_exact(&mut pcm).await?;
                    socket.send(Message::Binary(pcm.to_vec().into())).await?;
                    Ok::<_, anyhow::Error>(())
                }).await??;
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            _ => return Ok(()),
        }
    }
}
