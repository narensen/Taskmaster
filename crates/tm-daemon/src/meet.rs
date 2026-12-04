//! Live Video/Audio Meeting Agent (`meet_join`, `meet_listen`, `meet_speak`, `meet_chat`, `meet_leave`).
//!
//! Combines Virtual Computer's Chrome CDP bridge with isolated PipeWire virtual audio routing
//! (`tm_meet_spk_in` monitor for hearing calls silently + `tm_meet_mic_in` virtual mic for
//! speaking without touching the user's headphones or physical microphone), DOM live-caption
//! capture, optional OpenAI/Gemini audio transcription & neural TTS, and offline `libespeak-ng`
//! WAV synthesis.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant};

use crate::browser_cdp::BrowserCdpTools;
use crate::live::Live;
use crate::secrets::SecretVault;
use crate::virtual_desktop::{
    self, MEET_MIC_IN_NAME, MEET_MIC_SOURCE_NAME, MEET_MONITOR_NAME, MEET_SINK_NAME,
};
use crate::web_access::{WebRole, mcp_err, mcp_ok};

#[derive(Default)]
struct MeetSessionState {
    active_url: Option<String>,
    in_call: bool,
    captions_seen: Vec<String>,
    chats_seen: HashSet<String>,
    transcript: Vec<String>,
    recorder: Option<Child>,
    recording_wav: Option<PathBuf>,
}

/// MCP extension giving Taskmaster agents end-to-end Google Meet / Jitsi / Zoom web call tools.
pub struct MeetTools {
    cdp: Arc<BrowserCdpTools>,
    live: Arc<Live>,
    root: PathBuf,
    state: Mutex<MeetSessionState>,
}

impl Drop for MeetTools {
    fn drop(&mut self) {
        if let Some(mut rec) = self.state.lock().unwrap().recorder.take() {
            let _ = rec.kill();
            let _ = rec.wait();
        }
    }
}

impl MeetTools {
    pub fn new(cdp: Arc<BrowserCdpTools>, live: Arc<Live>, root: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            cdp,
            live,
            root,
            state: Mutex::new(MeetSessionState::default()),
        })
    }

    async fn handle_join(&self, grant: &Grant, args: &Value) -> Value {
        let Some(raw_url) = args.get("url").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`url` is required (e.g. https://meet.google.com/abc-defg-hij)");
        };
        let url = if raw_url.contains("://") {
            raw_url.to_string()
        } else {
            format!("https://{raw_url}")
        };
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return mcp_err("meeting `url` must start with https:// or http://");
        }

        let want_camera = args.get("camera").and_then(Value::as_bool).unwrap_or(false);
        let mute_mic = args.get("mute_mic").and_then(Value::as_bool).unwrap_or(false);
        let enable_captions = args.get("captions").and_then(Value::as_bool).unwrap_or(true);
        let record_audio = args.get("record_audio").and_then(Value::as_bool).unwrap_or(true);

        let audio = tokio::task::spawn_blocking(virtual_desktop::ensure_virtual_audio)
            .await
            .unwrap_or_else(|_| virtual_desktop::VirtualAudioStatus {
                active: false,
                available: false,
                sink: MEET_SINK_NAME.into(),
                monitor: MEET_MONITOR_NAME.into(),
                mic_in: MEET_MIC_IN_NAME.into(),
                mic_source: MEET_MIC_SOURCE_NAME.into(),
                error: Some("virtual audio task failed".into()),
            });

        if let Err(err) = self.cdp.open_url_and_settle(&url).await {
            return mcp_err(&format!("failed to open meeting URL in Virtual Chrome: {err:#}"));
        }

        // Wait briefly for pre-join React/Meet controls to hydrate, then configure devices & click Join.
        let mut join_info = Value::Null;
        for attempt in 0..8 {
            tokio::time::sleep(Duration::from_millis(if attempt == 0 { 900 } else { 700 })).await;
            let js = build_join_js(want_camera, mute_mic, audio.active, enable_captions);
            match self.cdp.eval_active_json(&js).await {
                Ok(v) => {
                    join_info = v.clone();
                    let clicked = v["clickedJoin"].as_bool().unwrap_or(false);
                    let in_call = v["inCall"].as_bool().unwrap_or(false);
                    if in_call || clicked {
                        if clicked && !in_call {
                            tokio::time::sleep(Duration::from_millis(2200)).await;
                            let check = build_join_js(want_camera, mute_mic, audio.active, enable_captions);
                            if let Ok(v2) = self.cdp.eval_active_json(&check).await {
                                join_info = v2;
                            }
                        }
                        break;
                    }
                }
                Err(err) => {
                    if attempt == 7 {
                        return mcp_err(&format!("meeting DOM error: {err:#}"));
                    }
                }
            }
        }

        let in_call = join_info["inCall"].as_bool().unwrap_or(false);
        let wav_path = if record_audio && audio.active && !cfg!(test) {
            self.start_audio_recording()
        } else {
            None
        };

        {
            let mut st = self.state.lock().unwrap();
            st.active_url = Some(url.clone());
            st.in_call = in_call;
            st.captions_seen.clear();
            st.chats_seen.clear();
            st.transcript.push(format!("## Meeting joined: {url}"));
            if let Some(ref p) = wav_path {
                st.recording_wav = Some(p.clone());
            }
        }

        self.live.push(
            &grant.run,
            &WebRole::agent_tag(grant),
            "meet_joined",
            json!({
                "url": url,
                "in_call": in_call,
                "audio_active": audio.active,
                "recording_wav": wav_path,
            }),
        );

        mcp_ok(
            &json!({
                "ok": true,
                "url": url,
                "in_call": in_call,
                "virtual_audio": audio,
                "recording_wav": wav_path,
                "dom_state": join_info,
            })
            .to_string(),
        )
    }

    fn start_audio_recording(&self) -> Option<PathBuf> {
        let out_dir = meetings_dir();
        let _ = std::fs::create_dir_all(&out_dir);
        let stem = crate::secret::random_hex(4).unwrap_or_else(|_| "call".into());
        let wav = out_dir.join(format!("meet-{stem}.wav"));
        let pw_rec = tm_harness::sandbox::resolve_binary("pw-record").ok()?;
        let child = std::process::Command::new(pw_rec)
            .args([
                "--target",
                MEET_MONITOR_NAME,
                "--format=s16",
                "--rate=16000",
                "--channels=1",
            ])
            .arg(&wav)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut st = self.state.lock().unwrap();
        if let Some(mut old) = st.recorder.replace(child) {
            let _ = old.kill();
            let _ = old.wait();
        }
        Some(wav)
    }

    async fn handle_listen(&self, grant: &Grant, args: &Value) -> Value {
        let wait_secs = args.get("wait_secs").and_then(Value::as_u64).unwrap_or(0).min(15);
        let transcribe_audio = args.get("transcribe_audio").and_then(Value::as_bool).unwrap_or(false);

        let audio_transcript = if transcribe_audio {
            let secs = wait_secs.max(3);
            capture_and_transcribe_audio(secs).await.ok().flatten()
        } else {
            if wait_secs > 0 {
                tokio::time::sleep(Duration::from_secs(wait_secs)).await;
            }
            None
        };

        let scrape = match self.cdp.eval_active_json(JS_SCRAPE_CALL).await {
            Ok(v) => v,
            Err(err) => return mcp_err(&format!("failed inspecting meeting tab: {err:#}")),
        };

        let in_call = scrape["inCall"].as_bool().unwrap_or(false);
        let status_label = scrape["status"].as_str().unwrap_or("unknown").to_string();
        let raw_captions: Vec<String> = scrape["captions"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let raw_chats: Vec<String> = scrape["chats"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();

        let (new_captions, new_chats, recent_transcript) = {
            let mut st = self.state.lock().unwrap();
            st.in_call = in_call;
            let delta_cap = merge_caption_delta(&mut st.captions_seen, &raw_captions);
            for line in &delta_cap {
                st.transcript.push(line.clone());
            }
            let mut delta_chat = Vec::new();
            for c in &raw_chats {
                if st.chats_seen.insert(c.clone()) {
                    delta_chat.push(c.clone());
                    st.transcript.push(format!("[Chat] {c}"));
                }
            }
            if let Some(ref audio_tx) = audio_transcript {
                st.transcript.push(format!("[Audio] {audio_tx}"));
            }
            let tail_start = st.transcript.len().saturating_sub(20);
            (delta_cap, delta_chat, st.transcript[tail_start..].to_vec())
        };

        if !new_captions.is_empty() || audio_transcript.is_some() {
            let preview = if !new_captions.is_empty() {
                new_captions.join(" | ")
            } else {
                audio_transcript.clone().unwrap_or_default()
            };
            self.live.push(
                &grant.run,
                &WebRole::agent_tag(grant),
                "meet_caption",
                json!({
                    "lines": new_captions,
                    "audio_transcript": audio_transcript,
                    "message": preview.chars().take(240).collect::<String>(),
                }),
            );
        }

        mcp_ok(
            &json!({
                "in_call": in_call,
                "status": status_label,
                "new_captions": new_captions,
                "new_chats": new_chats,
                "audio_transcript": audio_transcript,
                "recent_transcript": recent_transcript,
            })
            .to_string(),
        )
    }

    async fn handle_speak(&self, grant: &Grant, args: &Value) -> Value {
        let Some(text) = args.get("text").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`text` is required for meet_speak");
        };
        let voice = args
            .get("voice")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let auto_unmute = args.get("unmute").and_then(Value::as_bool).unwrap_or(true);

        let audio = tokio::task::spawn_blocking(virtual_desktop::ensure_virtual_audio)
            .await
            .ok();
        if !audio.as_ref().is_some_and(|a| a.active) {
            return mcp_err("PipeWire virtual audio bridge is not active (`pw-loopback` / `pw-play` required); fall back to `meet_chat` for text chat.");
        }

        let tmp_wav = std::env::temp_dir().join(format!(
            "tm-speak-{}.wav",
            crate::secret::random_hex(4).unwrap_or_else(|_| "tts".into())
        ));
        let text_owned = text.to_string();
        let wav_clone = tmp_wav.clone();
        let engine = match tokio::task::spawn_blocking(move || synthesize_speech_wav(&text_owned, voice.as_deref(), &wav_clone)).await {
            Ok(Ok(eng)) => eng,
            Ok(Err(err)) => return mcp_err(&format!("speech synthesis failed: {err:#}")),
            Err(err) => return mcp_err(&format!("TTS task failed: {err}")),
        };

        let mut toggled_unmute = false;
        if auto_unmute
            && let Ok(res) = self.cdp.eval_active_json(JS_ENSURE_MIC_UNMUTED).await
        {
            toggled_unmute = res["toggled"].as_bool().unwrap_or(false);
            if toggled_unmute {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }

        let play_res = match tm_harness::sandbox::resolve_binary("pw-play") {
            Ok(pw_play) => {
                tokio::process::Command::new(pw_play)
                    .args([
                        "--media-role=Communication",
                        "--volume=1.0",
                        "--target",
                        MEET_MIC_IN_NAME,
                    ])
                    .arg(&tmp_wav)
                    .output()
                    .await
            }
            Err(err) => {
                let _ = std::fs::remove_file(&tmp_wav);
                return mcp_err(&format!("pw-play not found: {err:#}"));
            }
        };
        let _ = std::fs::remove_file(&tmp_wav);

        if toggled_unmute && args.get("remute").and_then(Value::as_bool).unwrap_or(false) {
            let _ = self.cdp.eval_active_json(JS_TOGGLE_MIC).await;
        }

        match play_res {
            Ok(o) if o.status.success() => {
                self.state
                    .lock()
                    .unwrap()
                    .transcript
                    .push(format!("[Taskmaster (voice)]: {text}"));
                self.live.push(
                    &grant.run,
                    &WebRole::agent_tag(grant),
                    "meet_spoke",
                    json!({ "text": text, "engine": engine }),
                );
                mcp_ok(&json!({ "ok": true, "spoken": text, "engine": engine, "mic_sink": MEET_MIC_IN_NAME }).to_string())
            }
            Ok(o) => mcp_err(&format!("pw-play failed: {}", String::from_utf8_lossy(&o.stderr).trim())),
            Err(err) => mcp_err(&format!("failed executing pw-play: {err}")),
        }
    }

    async fn handle_chat(&self, grant: &Grant, args: &Value) -> Value {
        let action = args.get("action").and_then(Value::as_str).unwrap_or("send");
        if action == "read" {
            return match self.cdp.eval_active_json(JS_OPEN_AND_READ_CHAT).await {
                Ok(v) => mcp_ok(&v.to_string()),
                Err(err) => mcp_err(&format!("failed reading meeting chat: {err:#}")),
            };
        }
        let Some(msg) = args.get("message").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return mcp_err("`message` is required when action='send'");
        };
        if let Err(err) = self.cdp.eval_active_json(JS_OPEN_CHAT_DRAWER).await {
            return mcp_err(&format!("could not open chat panel: {err:#}"));
        }
        tokio::time::sleep(Duration::from_millis(350)).await;
        let selector = "textarea[aria-label*='message' i], textarea[placeholder*='message' i], input[aria-label*='message' i], [contenteditable='true'][aria-label*='message' i], textarea";
        if let Err(err) = self.cdp.fill_and_enter_selector(selector, msg).await {
            return mcp_err(&format!("failed sending meeting chat message: {err:#}"));
        }
        self.state
            .lock()
            .unwrap()
            .transcript
            .push(format!("[Taskmaster (chat)]: {msg}"));
        self.live.push(
            &grant.run,
            &WebRole::agent_tag(grant),
            "meet_chat",
            json!({ "message": msg }),
        );
        mcp_ok(&json!({ "ok": true, "sent": msg }).to_string())
    }

    async fn handle_leave(&self, grant: &Grant, args: &Value) -> Value {
        let save = args.get("save_transcript").and_then(Value::as_bool).unwrap_or(true);
        let _ = self.cdp.eval_active_json(JS_LEAVE_CALL).await;

        let (wav_path, lines) = {
            let mut st = self.state.lock().unwrap();
            st.in_call = false;
            if let Some(mut rec) = st.recorder.take() {
                let _ = rec.kill();
                let _ = rec.wait();
            }
            (st.recording_wav.take(), st.transcript.clone())
        };

        tokio::task::spawn_blocking(virtual_desktop::stop_virtual_audio)
            .await
            .ok();

        let transcript_path = if save && !cfg!(test) && !lines.is_empty() {
            let dir = meetings_dir();
            let _ = std::fs::create_dir_all(&dir);
            let stem = crate::secret::random_hex(4).unwrap_or_else(|_| "notes".into());
            let path = dir.join(format!("meet-{stem}.md"));
            let body = format!(
                "# Meeting Transcript\n\nRecorded at {}\n\n{}\n",
                crate::time::rfc3339_now(),
                lines.join("\n")
            );
            std::fs::write(&path, body).ok().map(|()| path)
        } else {
            None
        };

        self.live.push(
            &grant.run,
            &WebRole::agent_tag(grant),
            "meet_left",
            json!({
                "transcript_path": transcript_path,
                "wav_path": wav_path,
                "lines": lines.len(),
            }),
        );

        let _ = &self.root;
        mcp_ok(
            &json!({
                "ok": true,
                "transcript_path": transcript_path,
                "wav_path": wav_path,
                "lines": lines.len(),
            })
            .to_string(),
        )
    }
}

fn meetings_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Documents")
        .join("Taskmaster")
        .join("meetings")
}

/// Merge new live DOM captions without repeating in-place growing lines from Google Meet.
pub(crate) fn merge_caption_delta(seen: &mut Vec<String>, current: &[String]) -> Vec<String> {
    let mut added = Vec::new();
    for line in current {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(last) = seen.last_mut() {
            if last == trimmed {
                continue;
            }
            let same_speaker = last.split(':').next() == trimmed.split(':').next();
            if same_speaker && trimmed.starts_with(last.as_str()) {
                let ext = trimmed[last.len()..].trim();
                *last = trimmed.to_string();
                if !ext.is_empty() {
                    added.push(trimmed.to_string());
                }
                continue;
            }
        }
        if !seen.iter().rev().take(6).any(|old| old == trimmed) {
            seen.push(trimmed.to_string());
            if seen.len() > 200 {
                seen.remove(0);
            }
            added.push(trimmed.to_string());
        }
    }
    added
}

fn lookup_api_key(names: &[&str]) -> Option<String> {
    for name in names {
        if let Ok(v) = std::env::var(name)
            && !v.trim().is_empty()
        {
            return Some(v.trim().to_string());
        }
        if let Ok(Some(v)) = crate::web_access::default_vault().get("taskmaster-secrets", name)
            && !v.trim().is_empty()
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

/// Synthesize speech into a WAV file using OpenAI TTS when configured, else offline `espeak-ng` / `libespeak-ng`.
pub(crate) fn synthesize_speech_wav(text: &str, voice: Option<&str>, out_wav: &Path) -> anyhow::Result<&'static str> {
    if !cfg!(test)
        && let Some(api_key) = lookup_api_key(&["OPENAI_API_KEY"])
    {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).build();
        let resp = agent
            .post("https://api.openai.com/v1/audio/speech")
            .set("Authorization", &format!("Bearer {api_key}"))
            .send_json(json!({
                "model": "gpt-4o-mini-tts",
                "voice": voice.unwrap_or("alloy"),
                "input": text,
                "response_format": "wav",
            }));
        if let Ok(r) = resp {
            let mut buf = Vec::new();
            use std::io::Read as _;
            if r.into_reader().take(16 * 1024 * 1024).read_to_end(&mut buf).is_ok() && buf.len() > 44 {
                std::fs::write(out_wav, &buf)?;
                return Ok("openai-tts");
            }
        }
    }

    for cli in ["espeak-ng", "espeak"] {
        if let Ok(bin) = tm_harness::sandbox::resolve_binary(cli) {
            let status = std::process::Command::new(bin)
                .args(["-v", voice.unwrap_or("en"), "-w"])
                .arg(out_wav)
                .arg(text)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()?;
            if status.success() && out_wav.exists() {
                return Ok("espeak-cli");
            }
        }
    }

    let lib_path = [
        "/usr/lib/x86_64-linux-gnu/libespeak-ng.so.1",
        "/usr/lib/aarch64-linux-gnu/libespeak-ng.so.1",
        "/usr/lib/libespeak-ng.so.1",
    ]
    .into_iter()
    .find(|p| Path::new(p).exists())
    .ok_or_else(|| anyhow::anyhow!("no offline TTS found (install espeak-ng or set OPENAI_API_KEY)"))?;

    let txt_tmp = out_wav.with_extension("txt");
    std::fs::write(&txt_tmp, text)?;
    let py_script = r#"
import ctypes, os, wave
txt = open(os.environ['TM_TTS_TXT'], 'rb').read()
lib = ctypes.CDLL(os.environ['TM_ESPEAK_LIB'])
samples = bytearray()
CB = ctypes.CFUNCTYPE(ctypes.c_int, ctypes.POINTER(ctypes.c_short), ctypes.c_int, ctypes.c_void_p)
@CB
def cb(wav, numsamples, events):
    if numsamples > 0 and wav:
        samples.extend(ctypes.string_at(wav, numsamples * 2))
    return 0
lib.espeak_Initialize.restype = ctypes.c_int
rate = lib.espeak_Initialize(2, 0, None, 0)
lib.espeak_SetSynthCallback(cb)
lib.espeak_SetVoiceByName(os.environ.get('TM_TTS_VOICE', 'en').encode('utf-8'))
lib.espeak_Synth(txt, len(txt) + 1, 0, 0, 0, 1, None, None)
lib.espeak_Synchronize()
with wave.open(os.environ['TM_TTS_WAV'], 'wb') as wf:
    wf.setnchannels(1)
    wf.setsampwidth(2)
    wf.setframerate(rate or 22050)
    wf.writeframes(samples)
"#;
    let status = std::process::Command::new("python3")
        .arg("-c")
        .arg(py_script)
        .env("TM_TTS_TXT", &txt_tmp)
        .env("TM_TTS_WAV", out_wav)
        .env("TM_ESPEAK_LIB", lib_path)
        .env("TM_TTS_VOICE", voice.unwrap_or("en"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = std::fs::remove_file(&txt_tmp);
    match status {
        Ok(s) if s.success() && out_wav.exists() => Ok("libespeak-ng"),
        _ => anyhow::bail!("failed synthesizing WAV with libespeak-ng"),
    }
}

async fn capture_and_transcribe_audio(secs: u64) -> anyhow::Result<Option<String>> {
    let pw_rec = tm_harness::sandbox::resolve_binary("pw-record")?;
    let wav = std::env::temp_dir().join(format!(
        "tm-stt-{}.wav",
        crate::secret::random_hex(4).unwrap_or_else(|_| "stt".into())
    ));
    let mut child = tokio::process::Command::new(pw_rec)
        .args(["--target", MEET_MONITOR_NAME, "--format=s16", "--rate=16000", "--channels=1"])
        .arg(&wav)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    tokio::time::sleep(Duration::from_secs(secs)).await;
    let _ = child.kill().await;
    let _ = child.wait().await;

    let bytes = tokio::fs::read(&wav).await.unwrap_or_default();
    let _ = tokio::fs::remove_file(&wav).await;
    if !pcm_has_speech(&bytes) {
        return Ok(None);
    }

    if let Some(api_key) = lookup_api_key(&["GEMINI_API_KEY", "GOOGLE_API_KEY"]) {
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let endpoint = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent?key={api_key}"
        );
        let res = tokio::task::spawn_blocking(move || {
            let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).build();
            let resp = agent.post(&endpoint).send_json(json!({
                "contents": [{
                    "parts": [
                        { "text": "Transcribe only the spoken dialogue concisely. Return empty string if no speech." },
                        { "inline_data": { "mime_type": "audio/wav", "data": b64 } }
                    ]
                }]
            }));
            resp.ok().and_then(|r| r.into_json::<Value>().ok())
        })
        .await
        .ok()
        .flatten();
        if let Some(val) = res
            && let Some(txt) = val["candidates"][0]["content"]["parts"][0]["text"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            return Ok(Some(txt.to_string()));
        }
    }

    Ok(Some("[speech audio detected on virtual speaker monitor]".to_string()))
}

fn pcm_has_speech(wav: &[u8]) -> bool {
    if wav.len() <= 44 {
        return false;
    }
    let samples = &wav[44..];
    let mut sum_sq: f64 = 0.0;
    let mut count = 0usize;
    for chunk in samples.chunks_exact(2) {
        let s = i16::from_le_bytes([chunk[0], chunk[1]]) as f64;
        sum_sq += s * s;
        count += 1;
    }
    if count == 0 {
        return false;
    }
    (sum_sq / count as f64).sqrt() > 140.0
}

fn build_join_js(camera: bool, mute_mic: bool, has_audio: bool, captions: bool) -> String {
    format!(
        r#"(() => {{
  const wantCam = {camera};
  const wantMute = {mute_mic};
  const hasAudio = {has_audio};
  const wantCaptions = {captions};
  const vis = (el) => el && el.offsetParent !== null && !el.disabled && el.getAttribute('aria-disabled') !== 'true';
  const btns = [...document.querySelectorAll('button, [role="button"]')].filter(vis);
  const textOf = (el) => ((el.getAttribute('aria-label') || '') + ' ' + (el.innerText || '')).trim();

  // Dismiss helper overlays when needed.
  if (!hasAudio) {{
    const cont = btns.find(b => /continue without/i.test(textOf(b)));
    if (cont) cont.click();
  }}
  const gotIt = btns.find(b => /^(got it|dismiss)$/i.test(textOf(b)));
  if (gotIt) gotIt.click();

  // Configure camera & microphone toggles cleanly.
  const camBtn = btns.find(b => /camera/i.test(textOf(b)) && !/settings/i.test(textOf(b)));
  if (camBtn) {{
    const isOff = camBtn.getAttribute('data-is-muted') === 'true' || /turn on camera/i.test(textOf(camBtn));
    if (!wantCam && !isOff) camBtn.click();
    if (wantCam && isOff) camBtn.click();
  }}
  const micBtn = btns.find(b => /microphone|\bmic\b/i.test(textOf(b)) && !/settings/i.test(textOf(b)));
  if (micBtn) {{
    const isOff = micBtn.getAttribute('data-is-muted') === 'true' || /turn on microphone/i.test(textOf(micBtn));
    if (wantMute && !isOff) micBtn.click();
    if (!wantMute && isOff) micBtn.click();
  }}

  const joinBtn = btns.find(b => /^(join now|ask to join|switch here|join meeting|join call|join)$/i.test((b.innerText || '').trim()) || /join now|ask to join|join meeting/i.test(textOf(b)));
  let clickedJoin = false;
  if (joinBtn) {{
    joinBtn.click();
    clickedJoin = true;
  }}

  const leaveBtn = btns.find(b => /leave call|hang up|end call/i.test(textOf(b)));
  const inCall = Boolean(leaveBtn);

  if (inCall && wantCaptions) {{
    const capBtn = btns.find(b => /turn on captions|show captions/i.test(textOf(b)));
    if (capBtn) capBtn.click();
  }}

  return {{
    url: location.href,
    title: document.title,
    inCall,
    clickedJoin,
    hasCamBtn: Boolean(camBtn),
    hasMicBtn: Boolean(micBtn),
    waitingRoom: /asking to be let in|waiting for the host/i.test((document.body && document.body.innerText) || '')
  }};
}})()"#
    )
}

const JS_SCRAPE_CALL: &str = r#"(() => {
  const btns = [...document.querySelectorAll('button, [role="button"]')];
  const textOf = (el) => ((el.getAttribute('aria-label') || '') + ' ' + (el.innerText || '')).trim();
  const inCall = btns.some(b => /leave call|hang up|end call/i.test(textOf(b)));
  const bodyTxt = (document.body && document.body.innerText) || '';
  const status = inCall
    ? 'in_call'
    : /you left the meeting|returning to home screen/i.test(bodyTxt)
      ? 'ended'
      : /asking to be let in|waiting for the host/i.test(bodyTxt)
        ? 'waiting_room'
        : 'pre_join';

  const captions = [];
  // Google Meet caption containers
  for (const row of document.querySelectorAll('[jsname="YSxPC"], .a4cQT .nMcdL, [class*="caption"]')) {
    const spk = (row.querySelector('.KcIKyf, [jsname="r4nke"], .author')?.innerText || '').trim();
    const txt = (row.querySelector('.iTTPOb, .bh44bd, .VbkSUe, span')?.innerText || row.innerText || '').trim();
    if (txt) captions.push(spk && !txt.startsWith(spk) ? `${spk}: ${txt}` : txt);
  }
  if (!captions.length) {
    for (const el of document.querySelectorAll('[aria-live="polite"], [aria-live="assertive"]')) {
      const t = (el.innerText || '').trim();
      if (t && t.length > 1 && t.length < 400 && !/microphone|camera|captions/i.test(t)) captions.push(t);
    }
  }

  const chats = [];
  for (const m of document.querySelectorAll('[jsname="dTKtvb"], .GDhqjd, [data-message-text]')) {
    const who = (m.querySelector('.YTbUzc, .author')?.innerText || 'Participant').trim();
    const txt = (m.getAttribute('data-message-text') || m.querySelector('.oIy2qc, .message-body')?.innerText || m.innerText || '').trim();
    if (txt) chats.push(`${who}: ${txt}`);
  }

  return { status, inCall, captions: captions.slice(-15), chats: chats.slice(-15) };
})()"#;

const JS_ENSURE_MIC_UNMUTED: &str = r#"(() => {
  const btns = [...document.querySelectorAll('button, [role="button"]')];
  const mic = btns.find(b => /turn on microphone|unmute/i.test((b.getAttribute('aria-label') || '') + ' ' + (b.innerText || '')));
  if (mic) { mic.click(); return { toggled: true }; }
  return { toggled: false };
})()"#;

const JS_TOGGLE_MIC: &str = r#"(() => {
  const btns = [...document.querySelectorAll('button, [role="button"]')];
  const mic = btns.find(b => /microphone|\bmic\b/i.test(b.getAttribute('aria-label') || '') && !/settings/i.test(b.getAttribute('aria-label') || ''));
  if (mic) { mic.click(); return { toggled: true }; }
  return { toggled: false };
})()"#;

const JS_OPEN_CHAT_DRAWER: &str = r#"(() => {
  const input = document.querySelector("textarea[aria-label*='message' i], textarea");
  if (input && input.offsetParent !== null) return { open: true };
  const btn = [...document.querySelectorAll('button, [role="button"]')].find(b => /chat with everyone|open chat|^chat$/i.test((b.getAttribute('aria-label') || '') + ' ' + (b.innerText || '')));
  if (btn) { btn.click(); return { clicked: true }; }
  return { open: false };
})()"#;

const JS_OPEN_AND_READ_CHAT: &str = r#"(() => {
  const chats = [];
  for (const m of document.querySelectorAll('[jsname="dTKtvb"], .GDhqjd, [data-message-text]')) {
    const who = (m.querySelector('.YTbUzc, .author')?.innerText || 'Participant').trim();
    const txt = (m.getAttribute('data-message-text') || m.innerText || '').trim();
    if (txt) chats.push(`${who}: ${txt}`);
  }
  return { chats };
})()"#;

const JS_LEAVE_CALL: &str = r#"(() => {
  const btn = [...document.querySelectorAll('button, [role="button"]')].find(b => /leave call|hang up|end call/i.test((b.getAttribute('aria-label') || '') + ' ' + (b.innerText || '')));
  if (btn) { btn.click(); return { left: true }; }
  return { left: false };
})()"#;

#[async_trait::async_trait]
impl Extension for MeetTools {
    fn tools(&self, grant: &Grant) -> Vec<Value> {
        let role = WebRole::from_grant(grant);
        if !matches!(role, WebRole::Planner | WebRole::Worker) {
            return Vec::new();
        }
        vec![
            json!({
                "name": "meet_join",
                "description": "Join a live Google Meet, Jitsi, or Zoom web meeting in Virtual Chrome with isolated PipeWire virtual mic/speaker audio, optional camera, auto-enabled captions, and call recording.",
                "inputSchema": {
                    "type": "object",
                    "required": ["url"],
                    "properties": {
                        "url": { "type": "string", "description": "Meeting URL (e.g. https://meet.google.com/xxx-yyyy-zzz)" },
                        "camera": { "type": "boolean", "description": "Enable camera (default false)" },
                        "mute_mic": { "type": "boolean", "description": "Join with mic muted (default false)" },
                        "captions": { "type": "boolean", "description": "Auto-enable live captions (default true)" },
                        "record_audio": { "type": "boolean", "description": "Record virtual speaker WAV to ~/Documents/Taskmaster/meetings/ (default true)" }
                    }
                }
            }),
            json!({
                "name": "meet_listen",
                "description": "Read newly spoken live captions, chat messages, call state, and optional audio STT transcript from the active meeting.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "wait_secs": { "type": "integer", "description": "Seconds to listen/accumulate captions or audio before returning (0-15, default 0)" },
                        "transcribe_audio": { "type": "boolean", "description": "Also capture & transcribe raw incoming call audio via Gemini/OpenAI STT if keys exist (default false)" }
                    }
                }
            }),
            json!({
                "name": "meet_speak",
                "description": "Synthesize voice speech and play it directly into the meeting's isolated virtual microphone (using OpenAI neural TTS when available, else offline libespeak-ng).",
                "inputSchema": {
                    "type": "object",
                    "required": ["text"],
                    "properties": {
                        "text": { "type": "string", "description": "Exact words to speak aloud in the call" },
                        "voice": { "type": "string", "description": "Optional voice id (e.g. alloy, en)" },
                        "unmute": { "type": "boolean", "description": "Auto-unmute mic in UI before speaking (default true)" },
                        "remute": { "type": "boolean", "description": "Re-mute mic immediately after speaking (default false)" }
                    }
                }
            }),
            json!({
                "name": "meet_chat",
                "description": "Send or read messages inside the active meeting's text chat panel.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["send", "read"] },
                        "message": { "type": "string", "description": "Chat message text when action='send'" }
                    }
                }
            }),
            json!({
                "name": "meet_leave",
                "description": "Hang up / leave the meeting call cleanly, stop PipeWire virtual audio bridges, and save the Markdown meeting transcript.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "save_transcript": { "type": "boolean", "description": "Save transcript under ~/Documents/Taskmaster/meetings/ (default true)" }
                    }
                }
            }),
        ]
    }

    async fn call(&self, grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        let role = WebRole::from_grant(grant);
        if !matches!(role, WebRole::Planner | WebRole::Worker) {
            return None;
        }
        match tm_dictionary::strip_dict_prefix(name) {
            "meet_join" => Some(self.handle_join(grant, args).await),
            "meet_listen" => Some(self.handle_listen(grant, args).await),
            "meet_speak" => Some(self.handle_speak(grant, args).await),
            "meet_chat" => Some(self.handle_chat(grant, args).await),
            "meet_leave" => Some(self.handle_leave(grant, args).await),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caption_delta_merges_incremental_streaming_lines_without_duplicates() {
        let mut seen = Vec::new();
        let d1 = merge_caption_delta(&mut seen, &["Alice: Hey team".into(), "Bob: Ready".into()]);
        assert_eq!(d1, vec!["Alice: Hey team", "Bob: Ready"]);

        // Growing sentence from the same trailing speaker extends cleanly without duplicating old lines.
        let d2 = merge_caption_delta(&mut seen, &["Alice: Hey team".into(), "Bob: Ready when you are".into()]);
        assert_eq!(d2, vec!["Bob: Ready when you are"]);

        // Identical poll yields empty delta.
        let d3 = merge_caption_delta(&mut seen, &["Alice: Hey team".into(), "Bob: Ready when you are".into()]);
        assert!(d3.is_empty());
    }

    #[test]
    fn offline_espeak_synthesizes_valid_wav_header() {
        let out = std::env::temp_dir().join(format!("tm-tts-test-{}.wav", std::process::id()));
        let _ = std::fs::remove_file(&out);
        if let Ok(engine) = synthesize_speech_wav("Hello from Taskmaster.", None, &out) {
            let bytes = std::fs::read(&out).unwrap();
            assert!(bytes.len() > 44, "engine {engine} produced too small wav");
            assert_eq!(&bytes[0..4], b"RIFF");
            assert_eq!(&bytes[8..12], b"WAVE");
        }
        let _ = std::fs::remove_file(&out);
    }
}
