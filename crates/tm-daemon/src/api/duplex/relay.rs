//! Supabase Broadcast v1. Only ephemeral public keys cross the paired command
//! queue. No microphone data or shared secrets are stored in Postgres.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use ring::{aead, agreement, digest, rand::SystemRandom};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::MaybeTlsStream;

type Wire = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub(super) struct Channel {
    ws: Wire,
    topic: String,
    key: aead::LessSafeKey,
    sent: u64,
    received: u64,
    heartbeat: tokio::time::Interval,
}

fn nonce(direction: u8, seq: u64) -> aead::Nonce {
    let mut iv = [0; 12];
    iv[0] = direction;
    iv[4..].copy_from_slice(&seq.to_be_bytes());
    aead::Nonce::assume_unique_for_key(iv)
}

async fn post(ws: &mut Wire, topic: &str, event: &str, payload: Value, id: &str) -> anyhow::Result<()> {
    let body = json!({"topic":topic, "event":event, "payload":payload, "ref":id});
    timeout(Duration::from_secs(4), ws.send(Message::text(body.to_string()))).await??;
    Ok(())
}

impl Channel {
    // One call × 12.5 packets per second in each direction. A fixed 320-byte
    // Opus payload and monotonic counter bound work and reject replay.
    pub(super) async fn send(&mut self, message: Message) -> anyhow::Result<()> {
        let mut bytes = message.into_data().to_vec();
        self.sent += 1;
        self.key.seal_in_place_append_tag(nonce(1, self.sent), aead::Aad::empty(), &mut bytes)
            .map_err(|_| anyhow::anyhow!("audio encryption failed"))?;
        post(&mut self.ws, &self.topic, "broadcast", json!({
            "type":"broadcast", "event":"speaker", "payload":{"n":self.sent,"data":B64.encode(bytes)}
        }), &self.sent.to_string()).await
    }

    pub(super) async fn receive(&mut self) -> anyhow::Result<Message> {
        loop {
            let frame = tokio::select! {
                msg = self.ws.next() => msg.ok_or_else(|| anyhow::anyhow!("relay closed"))??,
                _ = self.heartbeat.tick() => {
                    post(&mut self.ws, "phoenix", "heartbeat", json!({}), "beat").await?;
                    continue
                }
            };
            if frame.is_close() { anyhow::bail!("relay closed"); }
            if !frame.is_text() { continue; }
            let msg: Value = serde_json::from_str(frame.to_text()?)?;
            if msg["topic"] != self.topic || msg["event"] != "broadcast" || msg["payload"]["event"] != "mic" { continue; }
            let packet = &msg["payload"]["payload"];
            let Some(n) = packet["n"].as_u64().filter(|&n| n > self.received) else { continue };
            let Ok(mut bytes) = B64.decode(packet["data"].as_str().unwrap_or("")) else { continue };
            let Ok(plain) = self.key.open_in_place(nonce(0, n), aead::Aad::empty(), &mut bytes) else { continue };
            self.received = n;
            return Ok(Message::Binary(plain.to_vec().into()));
        }
    }
}

async fn join(endpoint: &str, topic: &str) -> anyhow::Result<Wire> {
    let config = WebSocketConfig::default().max_message_size(Some(8192)).max_frame_size(Some(8192));
    let (mut ws, _) = tokio_tungstenite::connect_async_with_config(endpoint, Some(config), true).await?;
    post(&mut ws, topic, "phx_join", json!({"config":{"broadcast":{"self":false,"ack":false},"private":false}}), "join").await?;
    while let Some(frame) = ws.next().await {
        let frame = frame?;
        if !frame.is_text() { continue; }
        let msg: Value = serde_json::from_str(frame.to_text()?)?;
        if msg["ref"] == "join" && msg["event"] == "phx_reply" {
            anyhow::ensure!(msg["payload"]["status"] == "ok");
            return Ok(ws);
        }
    }
    anyhow::bail!("join failed")
}

pub(crate) async fn start_cloud_call(origin: &str, publishable: &str, payload: &Value) -> Result<Value, String> {
    let dir = worker_dir().map_err(|_| "Install the PersonaPlex worker on this computer.")?;
    let slot = CALL.try_acquire().map_err(|_| "Another call is active.")?;
    let invalid = "Invalid voice offer.";
    let peer = B64.decode(payload["publicKey"].as_str().ok_or(invalid)?).map_err(|_| invalid)?;
    let secret = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &SystemRandom::new()).map_err(|_| invalid)?;
    let public = secret.compute_public_key().map_err(|_| invalid)?;
    let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, peer);
    let key = agreement::agree_ephemeral(secret, &peer, |shared| digest::digest(&digest::SHA256, shared)).map_err(|_| invalid)?;
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key.as_ref()).map_err(|_| invalid)?);
    let topic = format!("realtime:tm-voice-{}", crate::secret::random_hex(24).map_err(|_| invalid)?);
    let mut url = url::Url::parse(origin).map_err(|_| invalid)?;
    if url.scheme() != "https" || publishable.is_empty() { return Err(invalid.into()); }
    url.set_scheme("wss").map_err(|_| invalid)?;
    url.set_path("/realtime/v1/websocket");
    url.query_pairs_mut().clear().append_pair("apikey", publishable).append_pair("vsn", "1.0.0");
    let ws = timeout(Duration::from_secs(8), join(url.as_str(), &topic)).await.ok()
        .and_then(Result::ok).ok_or("Could not join Supabase Realtime. Check Broadcast access.")?;
    let answer = json!({"topic": topic, "publicKey": B64.encode(public.as_ref())});
    tokio::spawn(async move {
        let _slot = slot;
        let mut channel = Channel { ws, topic, key, sent: 0, received: 0, heartbeat: tokio::time::interval(Duration::from_secs(18)) };
        // A stale command or abandoned phone must never start GPU inference.
        let Ok(Ok(Message::Binary(hello))) = timeout(Duration::from_secs(20), channel.receive()).await else { return };
        if hello.as_ref() != b"start" { return; }
        let mut socket = Socket::Cloud(Box::new(channel));
        let _ = timeout(Duration::from_secs(3600), conversation(&mut socket, dir, true)).await;
        let _ = socket.send(Message::text("ended")).await;
    });
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Opt-in smoke test. The companion test supplies an ephemeral WebCrypto
    // public key. Only the relay URL and publishable key are needed.
    #[tokio::test]
    #[ignore = "requires Supabase Realtime, GPU and a companion client"]
    async fn relay_audio_smoke() {
        let config: Value = serde_json::from_slice(&std::fs::read(std::env::var("TM_TEST_RELAY_CONFIG").unwrap()).unwrap()).unwrap();
        let public = std::env::var("TM_TEST_VOICE_PUBLIC").unwrap();
        let answer = start_cloud_call(config["url"].as_str().unwrap(), config["publishable_key"].as_str().unwrap(), &json!({"publicKey":public})).await.unwrap();
        println!("VOICE_ANSWER={answer}");
        timeout(Duration::from_secs(120), CALL.acquire()).await.unwrap().map(drop).unwrap();
    }
}
