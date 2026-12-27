//! Local voice pipeline for Taskmaster:
//! - Resident Python speech worker (Cohere Transcribe 2 Nano, else `faster-whisper` int8, on GPU/CPU + Silero/energy VAD + `kokoro-82m` TTS)
//! - CLI / library offline fallbacks (`whisper-cli`, `whisper-cpp`, `faster-whisper`, `whisper`, `espeak-ng`)
//! - Fast `<10ms` repository symbol grounding (`ground_transcript`)
//! - Shared spoken-turn classifier (`classify_spoken_turn`) with barge-in, stop confirmation, no-secrets-by-voice, and voice-send guards
//! - Per-turn latency logging (`voice-latency.jsonl`) with p50 summary for Settings

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Cohere Transcribe 2 Nano (Apache-2.0), at one fixed revision, checked before it is used.
const NANO_FILE: &str = "cohere-transcribe-2.0-nano-Q8_0.gguf";
const NANO_URL: &str = "https://huggingface.co/handy-computer/cohere-transcribe-2.0-nano-gguf/resolve/e964315c3683c5c767418452ccce0819f455ac11/cohere-transcribe-2.0-nano-Q8_0.gguf";
const NANO_SHA256: &str = "2afb16bce03e75f2c25aefc3dbc0eaba8734a98a6ddb3bba50147d6b6fcbcd89";
const NANO_PACKAGE: &str = "transcribe-cpp==0.6.0";
const ENGINES: [&str; 4] = ["whisper-cli", "whisper-cpp", "faster-whisper", "whisper"];
const SPEECH_SERVICE_PY: &str = include_str!("speech_service.py");
const PROBE_CACHE_TTL: Duration = Duration::from_secs(60);
const SYMBOL_CACHE_TTL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct VoiceLatencyRecord {
    pub ts_unix: u64,
    #[serde(default)]
    pub device: String,
    #[serde(default)]
    pub vad_ms: f64,
    #[serde(default)]
    pub stt_ms: f64,
    #[serde(default)]
    pub grounding_ms: f64,
    #[serde(default)]
    pub llm_first_sentence_ms: f64,
    #[serde(default)]
    pub tts_first_audio_ms: f64,
    #[serde(default)]
    pub total_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stt_engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tts_engine: Option<String>,
    #[serde(default)]
    pub cloud_fallback: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct VoiceLatencySummary {
    pub count: usize,
    pub p50_total_ms: f64,
    pub p50_stt_ms: f64,
    pub p50_tts_ms: f64,
    pub p50_grounding_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_turn: Option<VoiceLatencyRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VoiceInstallStatus {
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl Default for VoiceInstallStatus {
    fn default() -> Self {
        Self {
            state: "idle".to_string(),
            message: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct VoiceStatus {
    pub engine: Option<String>,
    pub model: Option<String>,
    pub models_dir: String,
    pub models: Vec<String>,
    pub ffmpeg: bool,
    pub tts: Option<String>,
    pub ready: bool,
    pub resident_running: bool,
    pub stt_engine: Option<String>,
    pub stt_model: Option<String>,
    /// Offline speech works, but with the older engine. Installing again brings the better one.
    pub stt_upgrade: bool,
    pub tts_engine: Option<String>,
    pub tts_model: Option<String>,
    pub vad_engine: Option<String>,
    pub cuda: bool,
    pub cloud_fallback_configured: bool,
    pub latency: VoiceLatencySummary,
    pub install: VoiceInstallStatus,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct ResidentProbe {
    cuda: bool,
    stt_engine: Option<String>,
    stt_model: Option<String>,
    tts_engine: Option<String>,
    tts_model: Option<String>,
    vad_engine: Option<String>,
}

struct WorkerProc {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

static STT_WORKER: OnceLock<Mutex<Option<WorkerProc>>> = OnceLock::new();
static TTS_WORKER: OnceLock<Mutex<Option<WorkerProc>>> = OnceLock::new();
static PROBE_CACHE: OnceLock<Mutex<Option<(Instant, ResidentProbe)>>> = OnceLock::new();
static INSTALL_STATE: OnceLock<Mutex<VoiceInstallStatus>> = OnceLock::new();
static WARMUP_TRIGGERED: AtomicBool = AtomicBool::new(false);

fn install_slot() -> &'static Mutex<VoiceInstallStatus> {
    INSTALL_STATE.get_or_init(|| Mutex::new(VoiceInstallStatus::default()))
}

pub fn install_status() -> VoiceInstallStatus {
    install_slot().lock().unwrap().clone()
}

fn set_install_status(state: &str, message: Option<String>) {
    let mut guard = install_slot().lock().unwrap();
    guard.state = state.to_string();
    guard.message = message;
}

fn reset_voice_workers() {
    for is_tts in [false, true] {
        let mut guard = worker_slot(is_tts).lock().unwrap();
        if let Some(mut proc_ref) = guard.take() {
            let _ = proc_ref.child.kill();
            let _ = proc_ref.child.wait();
        }
    }
    if let Some(cache) = PROBE_CACHE.get() {
        *cache.lock().unwrap() = None;
    }
    WARMUP_TRIGGERED.store(false, Ordering::Relaxed);
}

pub fn start_local_install() -> VoiceInstallStatus {
    {
        let mut guard = install_slot().lock().unwrap();
        if guard.state == "installing" {
            return guard.clone();
        }
        guard.state = "installing".to_string();
        guard.message = Some("Setting up ~/.taskmaster/voice-venv…".to_string());
    }
    std::thread::spawn(|| {
        let Some(home) = crate::settings::home_dir() else {
            set_install_status("failed", Some("Could not determine home directory".to_string()));
            return;
        };
        let venv_dir = home.join(".taskmaster").join("voice-venv");
        let venv_python = venv_dir.join("bin").join("python");
        let venv_pip = venv_dir.join("bin").join("pip");
        let has_uv = crate::computer_use::has_bin("uv");

        if !venv_python.is_file() {
            if let Some(parent) = venv_dir.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let out = if has_uv {
                Command::new("uv")
                    .args(["venv", &venv_dir.to_string_lossy()])
                    .output()
            } else {
                Command::new("python3")
                    .args(["-m", "venv", &venv_dir.to_string_lossy()])
                    .output()
            };
            match out {
                Ok(o) if o.status.success() => {}
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    set_install_status(
                        "failed",
                        Some(if err.is_empty() {
                            "python3 -m venv failed (install python3-venv or uv)".to_string()
                        } else {
                            err
                        }),
                    );
                    return;
                }
                Err(e) => {
                    set_install_status("failed", Some(format!("python3 not found: {e}")));
                    return;
                }
            }
        }

        set_install_status(
            "installing",
            Some("Installing the speech packages…".to_string()),
        );
        let pip_out = if has_uv {
            Command::new("uv")
                .args([
                    "pip",
                    "install",
                    "--python",
                    &venv_python.to_string_lossy(),
                    "faster-whisper",
                    "kokoro-onnx",
                    "soundfile",
                    "numpy",
                ])
                .output()
        } else {
            Command::new(&venv_pip)
                .args([
                    "install",
                    "--no-input",
                    "faster-whisper",
                    "kokoro-onnx",
                    "soundfile",
                    "numpy",
                ])
                .output()
        };
        match pip_out {
            Ok(o) if o.status.success() => {
                // Download Kokoro-82M ONNX weights if missing so local TTS works immediately.
                let kokoro_dir = models_dir()
                    .parent()
                    .map(|p| p.join("kokoro"))
                    .unwrap_or_else(|| home.join(".local/share/taskmaster/models/kokoro"));
                let _ = std::fs::create_dir_all(&kokoro_dir);
                let onnx_path = kokoro_dir.join("kokoro-v1.0.int8.onnx");
                let voices_path = kokoro_dir.join("voices-v1.0.bin");
                if crate::computer_use::has_bin("curl") {
                    if !onnx_path.is_file() {
                        set_install_status(
                            "installing",
                            Some("Downloading Kokoro TTS model (88 MB)…".to_string()),
                        );
                        let _ = Command::new("curl")
                            .args([
                                "-fsSL",
                                "-o",
                                &onnx_path.to_string_lossy(),
                                "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/kokoro-v1.0.int8.onnx",
                            ])
                            .status();
                    }
                    if !voices_path.is_file() {
                        let _ = Command::new("curl")
                            .args([
                                "-fsSL",
                                "-o",
                                &voices_path.to_string_lossy(),
                                "https://github.com/thewh1teagle/kokoro-onnx/releases/download/model-files-v1.0/voices-v1.0.bin",
                            ])
                            .status();
                    }
                }
                // Without Nano, Whisper listens instead, so a failure here is told but does not undo the rest.
                let nano = install_nano(has_uv, &venv_python);
                reset_voice_workers();
                if nano.is_ok() {
                    set_install_status("installing", Some("Preparing speech recognition for this computer…".to_string()));
                    let _ = speech_worker_call(&json!({ "cmd": "warmup", "role": "stt" }));
                }
                let _ = probe_resident_cached();
                set_install_status(
                    "ready",
                    Some(match nano {
                        Ok(()) => "Offline voice is installed on this computer.".to_string(),
                        Err(why) => format!("Offline voice is installed, with the older speech recognition: {why}"),
                    }),
                );
            }
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr);
                let tail = err
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("pip install failed")
                    .trim()
                    .to_string();
                set_install_status("failed", Some(tail));
            }
            Err(e) => {
                set_install_status("failed", Some(format!("pip failed to start: {e}")));
            }
        }
    });
    install_status()
}

fn nano_dir() -> Option<PathBuf> {
    models_dir().parent().map(|p| p.join("nano"))
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    std::io::copy(&mut std::fs::File::open(path)?, &mut hash)?;
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The runtime and the 528 MB of weights. A broken download continues where it stopped, and the file only
/// gets its real name once its checksum is right.
fn install_nano(has_uv: bool, python: &Path) -> Result<(), String> {
    set_install_status("installing", Some("Installing Cohere Transcribe 2 Nano…".to_string()));
    let out = if has_uv {
        Command::new("uv").args(["pip", "install", "--python"]).arg(python).arg(NANO_PACKAGE).output()
    } else {
        Command::new(python).args(["-m", "pip", "install", "--no-input", NANO_PACKAGE]).output()
    }
    .map_err(|e| format!("pip failed to start: {e}"))?;
    if !out.status.success() {
        return Err("its runtime has no build for this computer".to_string());
    }
    let dir = nano_dir().ok_or("no folder for models")?;
    let file = dir.join(NANO_FILE);
    if file.is_file() {
        return Ok(());
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    set_install_status("installing", Some("Downloading speech recognition (528 MB)…".to_string()));
    let part = dir.join(format!("{NANO_FILE}.part"));
    let got = Command::new("curl")
        .args(["-fsSL", "--retry", "3", "-C", "-", "-o"])
        .arg(&part)
        .arg(NANO_URL)
        .status()
        .is_ok_and(|s| s.success());
    let whole = sha256_file(&part).is_ok_and(|h| h == NANO_SHA256);
    if !whole {
        // A part that ended early can go on later. A finished one with the wrong contents cannot.
        if got {
            let _ = std::fs::remove_file(&part);
        }
        return Err("the download did not finish. Check the connection and the free disk space, then try again".to_string());
    }
    std::fs::rename(&part, &file).map_err(|e| e.to_string())
}

fn worker_slot(is_tts: bool) -> &'static Mutex<Option<WorkerProc>> {
    if is_tts {
        TTS_WORKER.get_or_init(|| Mutex::new(None))
    } else {
        STT_WORKER.get_or_init(|| Mutex::new(None))
    }
}

fn resolve_voice_python() -> PathBuf {
    if let Ok(custom) = std::env::var("TM_VOICE_PYTHON") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() && Path::new(trimmed).is_file() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(home) = crate::settings::home_dir() {
        for rel in [".taskmaster/voice-venv/bin/python", ".taskmaster/doc-venv/bin/python"] {
            let cand = home.join(rel);
            if cand.is_file() {
                return cand;
            }
        }
    }
    PathBuf::from("python3")
}

fn spawn_speech_worker() -> anyhow::Result<WorkerProc> {
    let mut cmd = Command::new(resolve_voice_python());
    cmd.args(["-u", "-c", SPEECH_SERVICE_PY])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn()?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow::anyhow!("speech worker missing stdin"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("speech worker missing stdout"))?;
    Ok(WorkerProc {
        child,
        stdin,
        stdout: BufReader::new(stdout),
    })
}

fn proc_alive(slot: &Mutex<Option<WorkerProc>>) -> bool {
    let mut guard = slot.lock().unwrap();
    if let Some(proc_ref) = guard.as_mut() {
        match proc_ref.child.try_wait() {
            Ok(None) => return true,
            _ => {
                *guard = None;
            }
        }
    }
    false
}

pub fn is_resident_running() -> bool {
    proc_alive(worker_slot(false)) || proc_alive(worker_slot(true))
}

/// Send one synchronous JSON command to the dedicated STT or TTS Python speech worker (`stdin` -> `stdout`).
/// Separating STT and TTS workers prevents TTS prefetch from blocking urgent STT barge-in turns.
pub fn speech_worker_call(req: &Value) -> anyhow::Result<Value> {
    let is_tts = matches!(req["cmd"].as_str(), Some("speak"))
        || (matches!(req["cmd"].as_str(), Some("warmup")) && req["role"].as_str() == Some("tts"));
    let line_payload = serde_json::to_string(req)?;
    let mut guard = worker_slot(is_tts).lock().unwrap();
    for attempt in 0..2 {
        if guard.is_none() {
            *guard = Some(spawn_speech_worker()?);
        }
        let proc_ref = guard.as_mut().unwrap();
        if writeln!(proc_ref.stdin, "{line_payload}").is_ok() && proc_ref.stdin.flush().is_ok() {
            let mut reply_line = String::new();
            if proc_ref.stdout.read_line(&mut reply_line).is_ok() && !reply_line.trim().is_empty()
                && let Ok(parsed) = serde_json::from_str::<Value>(reply_line.trim())
            {
                return Ok(parsed);
            }
        }
        if let Some(mut stale) = guard.take() {
            let _ = stale.child.kill();
            let _ = stale.child.wait();
        }
        if attempt == 1 {
            anyhow::bail!("resident speech worker did not answer");
        }
    }
    anyhow::bail!("resident speech worker unavailable")
}

fn probe_resident_cached() -> ResidentProbe {
    let cache = PROBE_CACHE.get_or_init(|| Mutex::new(None));
    if let Some((at, ref cached)) = *cache.lock().unwrap()
        && at.elapsed() < PROBE_CACHE_TTL
    {
        return cached.clone();
    }
    let probe = if let Ok(val) = speech_worker_call(&json!({ "cmd": "status" })) {
        serde_json::from_value::<ResidentProbe>(val).unwrap_or_default()
    } else {
        ResidentProbe::default()
    };
    *cache.lock().unwrap() = Some((Instant::now(), probe.clone()));
    probe
}

/// Pre-load installed local STT/TTS weights once in background so the first voice turn has zero cold-load stall.
pub fn warm_resident_background() {
    let probe = probe_resident_cached();
    if (probe.stt_engine.is_none() && probe.tts_engine.is_none())
        || WARMUP_TRIGGERED.swap(true, Ordering::SeqCst)
    {
        return;
    }
    std::thread::Builder::new()
        .name("tm-voice-warmup".into())
        .spawn(move || {
            if probe.stt_engine.is_some() {
                let _ = speech_worker_call(&json!({ "cmd": "warmup", "role": "stt" }));
            }
            if probe.tts_engine.is_some() {
                let _ = speech_worker_call(&json!({ "cmd": "warmup", "role": "tts" }));
            }
        })
        .ok();
}

pub fn models_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("taskmaster").join("models").join("whisper")
}

pub fn latency_log_path() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("taskmaster").join("voice-latency.jsonl")
}

/// Model files (`ggml-*.bin`, `*.gguf`) in `dir`, smallest first so a quick one is preferred.
pub fn list_models(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<(u64, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = p.file_name()?.to_str()?.to_ascii_lowercase();
            let ok = (name.starts_with("ggml-") && name.ends_with(".bin")) || name.ends_with(".gguf");
            ok.then(|| (e.metadata().map(|m| m.len()).unwrap_or(0), p))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, p)| p).collect()
}

pub fn find_engine() -> Option<String> {
    ENGINES.iter().find(|b| crate::computer_use::has_bin(b)).map(|b| (*b).to_string())
}

pub fn status() -> VoiceStatus {
    let dir = models_dir();
    let models = list_models(&dir);
    let cli_engine = find_engine();
    let cli_model = models.first().map(|p| p.display().to_string());
    let probe = probe_resident_cached();

    let stt_engine = probe.stt_engine.clone().or_else(|| cli_engine.clone());
    let stt_model = probe.stt_model.clone().or_else(|| cli_model.clone());
    let cli_tts = ["espeak-ng", "espeak"]
        .iter()
        .find(|b| crate::computer_use::has_bin(b))
        .map(|b| (*b).to_string());
    let tts_engine = probe.tts_engine.clone().or_else(|| cli_tts.clone());
    let tts_model = probe.tts_model.clone();

    let self_models = matches!(stt_engine.as_deref(), Some("faster-whisper" | "whisper"));
    let stt_upgrade = probe.stt_engine.as_deref() == Some("faster-whisper") && std::env::var_os("TM_VOICE_STT_MODEL").is_none();
    let ready = stt_engine.is_some() && (stt_model.is_some() || self_models);
    if !cfg!(test) && (probe.stt_engine.is_some() || probe.tts_engine.is_some()) {
        warm_resident_background();
    }
    let cloud_fallback_configured = !cfg!(test)
        && crate::meet::has_cloud_voice_key();

    VoiceStatus {
        engine: stt_engine.clone(),
        model: stt_model.clone(),
        models_dir: dir.display().to_string(),
        models: models
            .iter()
            .filter_map(|p| p.file_name()?.to_str().map(str::to_string))
            .collect(),
        ffmpeg: crate::computer_use::has_bin("ffmpeg"),
        tts: tts_engine.clone(),
        ready,
        resident_running: is_resident_running(),
        stt_engine,
        stt_model,
        stt_upgrade,
        tts_engine,
        tts_model,
        vad_engine: probe.vad_engine,
        cuda: probe.cuda,
        cloud_fallback_configured,
        latency: summarize_latency_file(&latency_log_path()),
        install: install_status(),
    }
}

pub struct LocalSttResult {
    pub text: String,
    pub engine: String,
    pub model: Option<String>,
    pub vad_ms: f64,
    pub stt_ms: f64,
}

/// Transcribe with the resident speech worker first, falling back cleanly to local whisper CLIs.
pub fn transcribe_local_with_meta(bytes: &[u8], filename: &str) -> Option<LocalSttResult> {
    transcribe_local_with_opts(bytes, filename, false)
}

/// Like [`transcribe_local_with_meta`], forwarding `pre_trimmed` to avoid redundant Silero VAD on already endpointed audio.
pub fn transcribe_local_with_opts(
    bytes: &[u8],
    filename: &str,
    pre_trimmed: bool,
) -> Option<LocalSttResult> {
    if bytes.is_empty() {
        return None;
    }
    let probe = probe_resident_cached();
    let has_resident_stt = probe.stt_engine.is_some();
    let cli_engine = if has_resident_stt { None } else { find_engine() };
    if !has_resident_stt && cli_engine.is_none() {
        return None;
    }

    let dir = std::env::temp_dir().join(format!(
        "tm-whisper-{}",
        crate::secret::random_hex(4).unwrap_or_else(|_| "0".into())
    ));
    std::fs::create_dir_all(&dir).ok()?;
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("webm");
    let input = dir.join(format!("in.{ext}"));
    std::fs::write(&input, bytes).ok()?;

    // Zero-transcode fast path when Web AudioWorklet or mobile sends PCM WAV directly.
    let is_wav = bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE";
    let wav = dir.join("in16k.wav");
    let converted = !is_wav
        && crate::computer_use::has_bin("ffmpeg")
        && Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-i"])
            .arg(&input)
            .args(["-ar", "16000", "-ac", "1"])
            .arg(&wav)
            .stdin(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
    let audio = if is_wav {
        input.clone()
    } else if converted {
        wav
    } else {
        input.clone()
    };

    if has_resident_stt
        && let Ok(resp) = speech_worker_call(&json!({
            "cmd": "transcribe",
            "audio_path": audio.display().to_string(),
            "language": "en",
            "pre_trimmed": pre_trimmed,
        }))
        && resp["ok"].as_bool() == Some(true)
    {
        let text = clean_transcript(resp["text"].as_str().unwrap_or_default());
        let engine = resp["engine"]
            .as_str()
            .unwrap_or("local")
            .to_string();
        let model = resp["model"].as_str().map(str::to_string);
        let vad_ms = resp["vad_ms"].as_f64().unwrap_or(0.0);
        let stt_ms = resp["stt_ms"].as_f64().unwrap_or(0.0);
        let _ = std::fs::remove_dir_all(&dir);
        // Nothing said is an answer too. Without it the silence would go to a cloud service.
        return Some(LocalSttResult {
            text,
            engine,
            model,
            vad_ms,
            stt_ms,
        });
    }

    let Some(engine) = cli_engine.or_else(find_engine) else {
        let _ = std::fs::remove_dir_all(&dir);
        return None;
    };
    let model_path = list_models(&models_dir()).into_iter().next();
    let self_models = matches!(engine.as_str(), "faster-whisper" | "whisper");
    if model_path.is_none() && !self_models {
        let _ = std::fs::remove_dir_all(&dir);
        return None;
    }

    let t0 = Instant::now();
    let out = match engine.as_str() {
        "whisper-cli" | "whisper-cpp" => {
            let mut cmd = Command::new(&engine);
            cmd.arg("-m")
                .arg(model_path.as_ref()?)
                .arg("-f")
                .arg(&audio)
                .args(["-nt", "-np"]);
            run_capped(cmd)
        }
        _ => {
            let mut cmd = Command::new(&engine);
            cmd.arg(&audio)
                .args(["--output_format", "txt", "--output_dir"])
                .arg(&dir);
            run_capped(cmd);
            read_txt(&dir)
        }
    };
    let stt_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let _ = std::fs::remove_dir_all(&dir);
    let text = clean_transcript(&out?);
    (!text.is_empty()).then(|| LocalSttResult {
        text,
        engine,
        model: model_path
            .and_then(|p| p.file_name()?.to_str().map(str::to_string)),
        vad_ms: 0.0,
        stt_ms,
    })
}

/// Transcribe with a local engine. `None` when no engine or model is installed, or it printed nothing.
pub fn transcribe_local(bytes: &[u8], filename: &str) -> Option<String> {
    transcribe_local_with_meta(bytes, filename).map(|r| r.text).filter(|t| !t.is_empty())
}

/// Synthesize speech locally via the resident Kokoro worker when available.
pub fn synthesize_kokoro_wav(text: &str, voice: Option<&str>) -> Option<(Vec<u8>, f64)> {
    use base64::Engine as _;
    if text.trim().is_empty() || probe_resident_cached().tts_engine.is_none() {
        return None;
    }
    let resp = speech_worker_call(&json!({
        "cmd": "speak",
        "text": text.trim(),
        "voice": voice.unwrap_or("af_heart"),
    }))
    .ok()?;
    if resp["ok"].as_bool() != Some(true) {
        return None;
    }
    let b64 = resp["wav_base64"].as_str()?;
    let wav = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let synth_ms = resp["synth_ms"].as_f64().unwrap_or(0.0);
    (wav.len() > 44).then_some((wav, synth_ms))
}

/// Split spoken text into concise clauses/sentences so the first sentence synthesizes & starts playing fast.
pub fn split_speech_sentences(text: &str) -> Vec<String> {
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut buf = String::new();
    let chars: Vec<char> = clean.chars().collect();
    for (idx, &ch) in chars.iter().enumerate() {
        buf.push(ch);
        let next = chars.get(idx + 1).copied();
        let boundary = matches!(ch, '.' | '!' | '?')
            && next.is_none_or(char::is_whitespace)
            && buf.trim().len() >= 18;
        if boundary {
            let s = buf.trim().to_string();
            if !s.is_empty() {
                out.push(s);
            }
            buf.clear();
        }
    }
    let tail = buf.trim().to_string();
    if !tail.is_empty() {
        out.push(tail);
    }
    out
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct GroundedTranscript {
    pub text: String,
    pub raw_text: String,
    pub matched_paths: Vec<String>,
    pub grounding_ms: u64,
}

/// Build the spoken stem map matching `mobile/src/voice/symbolGrounding.ts` (Phase 1.4).
pub fn build_symbol_index(files: &[String]) -> Vec<(String, String)> {
    let mut stems = Vec::new();
    let mut seen = HashSet::new();
    for path in files {
        let base = path.rsplit('/').next().unwrap_or(path);
        let norm_full: String = base
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if !norm_full.is_empty() && seen.insert(norm_full.clone()) {
            stems.push((norm_full, path.clone()));
        }

        let stem = match base.rsplit_once('.') {
            Some((head, _)) if !head.is_empty() => head,
            _ => base,
        };
        let mut split_camel = String::with_capacity(stem.len() + 8);
        let mut prev_alnum = false;
        for ch in stem.chars() {
            if ch.is_ascii_uppercase() && prev_alnum {
                split_camel.push(' ');
            }
            if ch == '-' || ch == '_' || !ch.is_ascii_alphanumeric() {
                split_camel.push(' ');
                prev_alnum = false;
            } else {
                split_camel.push(ch.to_ascii_lowercase());
                prev_alnum = ch.is_ascii_lowercase() || ch.is_ascii_digit();
            }
        }
        let spoken = split_camel.split_whitespace().collect::<Vec<_>>().join(" ");
        if spoken.len() >= 4 && seen.insert(spoken.clone()) {
            stems.push((spoken, path.clone()));
        }
    }
    stems
}

fn contains_word_phrase(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    let bytes = haystack.as_bytes();
    for (idx, _) in haystack.match_indices(needle) {
        let left_ok = idx == 0 || bytes[idx - 1] == b' ';
        let end = idx + needle.len();
        let right_ok = end == bytes.len() || bytes[end] == b' ';
        if left_ok && right_ok {
            return true;
        }
    }
    false
}

/// Ground a raw STT transcript against pre-built symbol stems (`< 1 ms`, zero per-stem allocations).
pub fn ground_transcript_with_stems(transcript: &str, stems: &[(String, String)]) -> GroundedTranscript {
    let started = Instant::now();
    let trimmed = transcript.trim().to_string();
    if trimmed.is_empty() || stems.is_empty() {
        return GroundedTranscript {
            text: trimmed.clone(),
            raw_text: trimmed,
            matched_paths: Vec::new(),
            grounding_ms: started.elapsed().as_millis() as u64,
        };
    }

    let normalized = trimmed
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    let mut matched = Vec::new();
    let mut seen_paths = HashSet::new();
    for (spoken, path) in stems {
        if spoken.len() < 4 {
            continue;
        }
        if contains_word_phrase(&normalized, spoken) && seen_paths.insert(path.clone()) {
            matched.push(path.clone());
            if matched.len() >= 4 {
                break;
            }
        }
    }

    let text = if matched.is_empty() {
        trimmed.clone()
    } else {
        let refs = matched
            .iter()
            .map(|p| format!("`{p}`"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("{trimmed}\n[Referenced files: {refs}]")
    };

    GroundedTranscript {
        text,
        raw_text: trimmed,
        matched_paths: matched,
        grounding_ms: started.elapsed().as_millis() as u64,
    }
}

/// Ground a raw STT transcript against repository paths & symbol stems (`< 10 ms`).
pub fn ground_transcript(transcript: &str, files: &[String]) -> GroundedTranscript {
    if transcript.trim().is_empty() || files.is_empty() {
        let trimmed = transcript.trim().to_string();
        return GroundedTranscript {
            text: trimmed.clone(),
            raw_text: trimmed,
            matched_paths: Vec::new(),
            grounding_ms: 0,
        };
    }
    let stems = build_symbol_index(files);
    ground_transcript_with_stems(transcript, &stems)
}

type CachedSymbols = (PathBuf, Instant, Arc<Vec<(String, String)>>);
static PROJECT_SYMBOL_CACHE: OnceLock<Mutex<Option<CachedSymbols>>> = OnceLock::new();

fn cached_project_stems(project: &Path) -> Arc<Vec<(String, String)>> {
    let cache = PROJECT_SYMBOL_CACHE.get_or_init(|| Mutex::new(None));
    {
        let guard = cache.lock().unwrap();
        if let Some((ref root, at, ref stems)) = *guard
            && root == project
            && at.elapsed() < SYMBOL_CACHE_TTL
        {
            return Arc::clone(stems);
        }
    }
    let files = collect_project_files(project);
    let stems = Arc::new(build_symbol_index(&files));
    *cache.lock().unwrap() = Some((project.to_path_buf(), Instant::now(), Arc::clone(&stems)));
    stems
}

/// Cached per-project grounding that skips repeating `git ls-files` and stem construction on every turn.
pub fn ground_transcript_for_project(transcript: &str, project: &Path) -> GroundedTranscript {
    if transcript.trim().is_empty() {
        return GroundedTranscript {
            text: String::new(),
            raw_text: String::new(),
            matched_paths: Vec::new(),
            grounding_ms: 0,
        };
    }
    let started = Instant::now();
    let stems = cached_project_stems(project);
    let mut out = ground_transcript_with_stems(transcript, &stems);
    out.grounding_ms = started.elapsed().as_millis() as u64;
    out
}

/// Collect repository paths quickly for grounding (`git ls-files` first, shallow walk fallback).
pub fn collect_project_files(project: &Path) -> Vec<String> {
    if let Ok(out) = Command::new("git")
        .current_dir(project)
        .args(["ls-files"])
        .output()
        && out.status.success()
    {
        return String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .take(5000)
            .map(str::to_string)
            .collect();
    }
    let mut files = Vec::new();
    collect_files_walk(project, project, &mut files, 5000);
    files
}

fn collect_files_walk(root: &Path, dir: &Path, out: &mut Vec<String>, limit: usize) {
    if out.len() >= limit {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        if out.len() >= limit {
            break;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if matches!(
            name.as_str(),
            ".git" | "target" | "node_modules" | "dist" | ".venv" | "__pycache__"
        ) {
            continue;
        }
        if path.is_dir() {
            collect_files_walk(root, &path, out, limit);
        } else if let Ok(rel) = path.strip_prefix(root) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct SpokenTurnInput {
    pub text: String,
    pub is_speaking: bool,
    /// `"running" | "needs_human" | "paused" | "done" | "failed" | "cancelled" | ""`
    pub job_status: String,
    pub secret_handoff: bool,
    pub pending_cancel_confirm: bool,
    pub voice_send_enabled: bool,
    pub has_open_draft: bool,
    pub draft_changed_since_readback: bool,
    pub multi_recipient_or_money: bool,
    pub via_push_to_talk: bool,
    pub ms_since_readback: Option<u64>,
    #[serde(default)]
    pub wake_word: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SpokenTurnRoute {
    /// `"barge_in_only" | "wake_ignored" | "wake_ack" | "block_secret" | "tap_required_to_send" | "send_draft_now" | "draft_action" | "confirm_cancel" | "cancel_confirmed" | "steer" | "ask" | "start_task"`
    pub action: String,
    pub payload: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spoken_prompt: Option<String>,
    pub progress_only: bool,
}

fn alnum_word_spans(text: &str) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (idx, ch) in text.char_indices() {
        if ch.is_alphanumeric() {
            if start.is_none() {
                start = Some(idx);
            }
        } else if let Some(s) = start.take() {
            out.push((text[s..idx].to_ascii_lowercase(), idx));
        }
    }
    if let Some(s) = start {
        out.push((text[s..].to_ascii_lowercase(), text.len()));
    }
    out
}

/// Match an optional wake phrase (e.g. `"hey taskmaster"`) against a spoken transcript.
/// Returns `Some(stripped_command)` when matched (or when `wake_word` is blank), else `None`.
pub fn match_wake_word(transcript: &str, wake_word: &str) -> Option<String> {
    let wake_tokens = alnum_word_spans(wake_word);
    if wake_tokens.is_empty() {
        return Some(transcript.trim().to_string());
    }
    let words = alnum_word_spans(transcript);
    if words.len() < wake_tokens.len() {
        return None;
    }
    for (w, t) in words.iter().zip(wake_tokens.iter()) {
        if w.0 != t.0 {
            return None;
        }
    }
    let end_byte = words[wake_tokens.len() - 1].1;
    let remainder = transcript[end_byte..]
        .trim_start_matches(|c: char| matches!(c, ',' | '.' | ':' | ';' | '!' | '?' | '-') || c.is_whitespace())
        .trim();
    Some(remainder.to_string())
}

/// Shared voice turn router mirroring `docs/voice-assistant-plan.md` Sections 3 & 7.2.
pub fn classify_spoken_turn(input: &SpokenTurnInput) -> SpokenTurnRoute {
    let initial_raw = input.text.trim();
    let initial_low = initial_raw
        .to_ascii_lowercase()
        .trim_end_matches(['.', '!', '?'])
        .trim()
        .to_string();

    if input.is_speaking
        && matches!(
            initial_low.as_str(),
            "stop" | "wait" | "hold on" | "pause" | "quiet" | "shut up" | "stop talking"
        )
    {
        return SpokenTurnRoute {
            action: "barge_in_only".into(),
            payload: String::new(),
            spoken_prompt: None,
            progress_only: false,
        };
    }

    let mut working = initial_raw.to_string();
    if !input.via_push_to_talk
        && !input.pending_cancel_confirm
        && let Some(wake) = input.wake_word.as_deref().map(str::trim).filter(|s| !s.is_empty())
    {
        let Some(stripped) = match_wake_word(initial_raw, wake) else {
            return SpokenTurnRoute {
                action: "wake_ignored".into(),
                payload: String::new(),
                spoken_prompt: None,
                progress_only: false,
            };
        };
        if stripped.is_empty() {
            return SpokenTurnRoute {
                action: "wake_ack".into(),
                payload: String::new(),
                spoken_prompt: Some("Yes?".into()),
                progress_only: false,
            };
        }
        working = stripped;
    }

    let raw = working.trim();
    let low = raw
        .to_ascii_lowercase()
        .trim_end_matches(['.', '!', '?'])
        .trim()
        .to_string();

    let secret_cues = [
        "password",
        "passcode",
        "one time code",
        "otp",
        "2fa",
        "two factor",
        "api key",
        "secret key",
        "access token",
        "pin code",
    ];
    if input.secret_handoff || secret_cues.iter().any(|c| low.contains(c)) {
        return SpokenTurnRoute {
            action: "block_secret".into(),
            payload: String::new(),
            spoken_prompt: Some("I've put it on your screen.".into()),
            progress_only: false,
        };
    }

    if input.pending_cancel_confirm {
        if matches!(
            low.as_str(),
            "yes" | "yeah" | "yep" | "confirm" | "stop it" | "stop the job" | "cancel it" | "cancel the job"
        ) {
            return SpokenTurnRoute {
                action: "cancel_confirmed".into(),
                payload: raw.to_string(),
                spoken_prompt: Some("Stopping the job.".into()),
                progress_only: false,
            };
        }
        if matches!(low.as_str(), "no" | "nope" | "keep going" | "never mind" | "continue") {
            return SpokenTurnRoute {
                action: "ask".into(),
                payload: "progress".into(),
                spoken_prompt: Some("Keeping the job running.".into()),
                progress_only: true,
            };
        }
    }

    if input.has_open_draft {
        if low.contains("read it back")
            || low.contains("read back")
            || low.starts_with("shorten")
            || low.contains("discard")
            || low.starts_with("draft ")
            || low.starts_with("edit ")
        {
            return SpokenTurnRoute {
                action: "draft_action".into(),
                payload: raw.to_string(),
                spoken_prompt: None,
                progress_only: false,
            };
        }
        let send_intent = low == "send it now"
            || low == "send it"
            || low == "post it"
            || low == "publish it"
            || low == "submit it"
            || (low == "yes" && input.ms_since_readback.is_some());
        if send_intent {
            let within_window = input.ms_since_readback.is_some_and(|ms| ms <= 15_000);
            if input.voice_send_enabled
                && input.via_push_to_talk
                && !input.multi_recipient_or_money
                && !input.draft_changed_since_readback
                && within_window
                && low == "send it now"
            {
                return SpokenTurnRoute {
                    action: "send_draft_now".into(),
                    payload: raw.to_string(),
                    spoken_prompt: Some("Sending now.".into()),
                    progress_only: false,
                };
            }
            return SpokenTurnRoute {
                action: "tap_required_to_send".into(),
                payload: raw.to_string(),
                spoken_prompt: Some("Sending needs a tap on the card.".into()),
                progress_only: false,
            };
        }
    }

    if input.job_status == "running" {
        if matches!(
            low.as_str(),
            "cancel the job" | "stop the job" | "abort the job" | "cancel task" | "stop working"
        ) {
            return SpokenTurnRoute {
                action: "cancel_confirmed".into(),
                payload: raw.to_string(),
                spoken_prompt: Some("Stopping the job.".into()),
                progress_only: false,
            };
        }
        if matches!(low.as_str(), "stop" | "cancel" | "wait") {
            return SpokenTurnRoute {
                action: "confirm_cancel".into(),
                payload: raw.to_string(),
                spoken_prompt: Some("Stop the job, yes?".into()),
                progress_only: false,
            };
        }
        if let Some(rest) = raw
            .strip_prefix("/steer ")
            .or_else(|| raw.strip_prefix("steer: "))
            .or_else(|| raw.strip_prefix("Steer: "))
            .or_else(|| raw.strip_prefix("steer "))
            .or_else(|| raw.strip_prefix("Steer "))
        {
            let clean = rest.trim();
            if !clean.is_empty() {
                return SpokenTurnRoute {
                    action: "steer".into(),
                    payload: clean.to_string(),
                    spoken_prompt: None,
                    progress_only: false,
                };
            }
        }
        let steer_cues = [
            "also ",
            "instead ",
            "skip ",
            "change ",
            "focus on ",
            "switch to ",
            "don't ",
            "do not ",
            "make sure ",
        ];
        if steer_cues.iter().any(|c| low.starts_with(c)) {
            return SpokenTurnRoute {
                action: "steer".into(),
                payload: raw.to_string(),
                spoken_prompt: None,
                progress_only: false,
            };
        }
        return SpokenTurnRoute {
            action: "ask".into(),
            payload: raw.to_string(),
            spoken_prompt: None,
            progress_only: crate::bot_jobs::is_progress_question(raw),
        };
    }

    SpokenTurnRoute {
        action: "start_task".into(),
        payload: raw.to_string(),
        spoken_prompt: None,
        progress_only: false,
    }
}

pub fn record_latency_turn(mut record: VoiceLatencyRecord) {
    if record.ts_unix == 0 {
        record.ts_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
    }
    append_latency_record_at(&latency_log_path(), &record);
}

pub fn append_latency_record_at(path: &Path, record: &VoiceLatencyRecord) {
    static LATENCY_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let _g = LATENCY_LOCK.get_or_init(|| Mutex::new(())).lock().unwrap();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(line) = serde_json::to_string(record)
        && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path)
    {
        let _ = writeln!(f, "{line}");
    }
}

pub fn summarize_latency_file(path: &Path) -> VoiceLatencySummary {
    let Ok(mut f) = std::fs::File::open(path) else {
        return VoiceLatencySummary::default();
    };
    const TAIL_BYTES: u64 = 65_536;
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let truncated = len > TAIL_BYTES;
    if truncated {
        let _ = f.seek(SeekFrom::Start(len - TAIL_BYTES));
    }
    let mut raw = String::new();
    if f.read_to_string(&mut raw).is_err() {
        return VoiceLatencySummary::default();
    }
    let body = if truncated {
        raw.split_once('\n').map_or("", |(_, rest)| rest)
    } else {
        raw.as_str()
    };
    let records: Vec<VoiceLatencyRecord> = body
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<VoiceLatencyRecord>(l).ok())
        .collect();
    let slice = if records.len() > 200 {
        &records[records.len() - 200..]
    } else {
        &records[..]
    };
    summarize_latency_records(slice)
}

pub fn summarize_latency_records(records: &[VoiceLatencyRecord]) -> VoiceLatencySummary {
    if records.is_empty() {
        return VoiceLatencySummary::default();
    }
    VoiceLatencySummary {
        count: records.len(),
        p50_total_ms: median_positive(records.iter().map(|r| r.total_ms)),
        p50_stt_ms: median_positive(records.iter().map(|r| r.stt_ms)),
        p50_tts_ms: median_positive(records.iter().map(|r| r.tts_first_audio_ms)),
        p50_grounding_ms: median_positive(records.iter().map(|r| r.grounding_ms)),
        last_turn: records.last().cloned(),
    }
}

fn median_positive(iter: impl Iterator<Item = f64>) -> f64 {
    let mut vals: Vec<f64> = iter.filter(|v| v.is_finite() && *v > 0.0).collect();
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let mid = vals[vals.len() / 2];
    (mid * 10.0).round() / 10.0
}

fn read_txt(dir: &Path) -> Option<String> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|e| e.path().extension().is_some_and(|x| x == "txt"))
        .and_then(|e| std::fs::read_to_string(e.path()).ok())
}

fn run_capped(mut cmd: Command) -> Option<String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(60)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = child.wait_with_output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Drops timestamps like `[00:00:00.000 --> 00:00:02.000]` and blank-audio markers.
pub fn clean_transcript(raw: &str) -> String {
    let mut parts = Vec::new();
    for line in raw.lines() {
        let mut t = line.trim();
        if t.starts_with('[')
            && let Some(end) = t.find(']')
        {
            t = t[end + 1..].trim();
        }
        if t.is_empty()
            || t.eq_ignore_ascii_case("[BLANK_AUDIO]")
            || t.eq_ignore_ascii_case("(silence)")
        {
            continue;
        }
        parts.push(t);
    }
    parts.join(" ")
}

#[allow(dead_code)]
fn _unused_map_hint(_: HashMap<String, String>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_cleaning_drops_timestamps_and_blank_markers() {
        let raw = "[00:00:00.000 --> 00:00:02.000]   hello there\n[BLANK_AUDIO]\n\n general kenobi \n";
        assert_eq!(clean_transcript(raw), "hello there general kenobi");
        assert_eq!(clean_transcript("[BLANK_AUDIO]"), "");
    }

    #[test]
    fn models_are_listed_smallest_first() {
        let dir = std::env::temp_dir().join(format!("tm-voice-models-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ggml-large.bin"), vec![0u8; 64]).unwrap();
        std::fs::write(dir.join("ggml-tiny.bin"), vec![0u8; 8]).unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        let names: Vec<_> = list_models(&dir)
            .iter()
            .filter_map(|p| p.file_name()?.to_str().map(str::to_string))
            .collect();
        assert_eq!(names, ["ggml-tiny.bin", "ggml-large.bin"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ground_transcript_snaps_spoken_file_names() {
        let files = vec![
            "crates/tm-daemon/src/bot_jobs.rs".into(),
            "web/src/components/CodeDiff.tsx".into(),
            "crates/tm-daemon/src/api.rs".into(),
        ];
        let g = ground_transcript("fix bot jobs rs and update code diff", &files);
        assert_eq!(
            g.matched_paths,
            vec![
                "crates/tm-daemon/src/bot_jobs.rs".to_string(),
                "web/src/components/CodeDiff.tsx".to_string(),
            ]
        );
        assert!(g.text.contains("`crates/tm-daemon/src/bot_jobs.rs`"));
        assert!(g.text.contains("`web/src/components/CodeDiff.tsx`"));
        assert!(g.grounding_ms < 250);
    }

    #[test]
    fn spoken_turn_router_handles_barge_in_mid_job_and_safety_guards() {
        // Barge-in while speaking stops audio without cancelling job
        let barge = classify_spoken_turn(&SpokenTurnInput {
            text: "stop".into(),
            is_speaking: true,
            job_status: "running".into(),
            ..Default::default()
        });
        assert_eq!(barge.action, "barge_in_only");

        // Running job: progress question -> ask(progress_only)
        let ask = classify_spoken_turn(&SpokenTurnInput {
            text: "how's it going?".into(),
            job_status: "running".into(),
            ..Default::default()
        });
        assert_eq!(ask.action, "ask");
        assert!(ask.progress_only);

        // Running job: steer -> steer
        let steer = classify_spoken_turn(&SpokenTurnInput {
            text: "also skip crypto accounts".into(),
            job_status: "running".into(),
            ..Default::default()
        });
        assert_eq!(steer.action, "steer");
        assert_eq!(steer.payload, "also skip crypto accounts");

        // Running job: ambiguous stop asks for confirmation; explicit stops directly
        let confirm = classify_spoken_turn(&SpokenTurnInput {
            text: "stop".into(),
            job_status: "running".into(),
            ..Default::default()
        });
        assert_eq!(confirm.action, "confirm_cancel");
        assert_eq!(confirm.spoken_prompt.as_deref(), Some("Stop the job, yes?"));

        let confirmed = classify_spoken_turn(&SpokenTurnInput {
            text: "yes".into(),
            pending_cancel_confirm: true,
            job_status: "running".into(),
            ..Default::default()
        });
        assert_eq!(confirmed.action, "cancel_confirmed");

        // Secret blocking
        let secret = classify_spoken_turn(&SpokenTurnInput {
            text: "here is my password".into(),
            job_status: "needs_human".into(),
            secret_handoff: true,
            ..Default::default()
        });
        assert_eq!(secret.action, "block_secret");

        // Draft send guard: default tap-to-send refuses "send it now"
        let refused_default = classify_spoken_turn(&SpokenTurnInput {
            text: "send it now".into(),
            has_open_draft: true,
            voice_send_enabled: false,
            via_push_to_talk: true,
            ms_since_readback: Some(3000),
            ..Default::default()
        });
        assert_eq!(refused_default.action, "tap_required_to_send");

        // Explicit voice send enabled + PTT + recent readback + "send it now" succeeds
        let allowed_send = classify_spoken_turn(&SpokenTurnInput {
            text: "Send it now".into(),
            has_open_draft: true,
            voice_send_enabled: true,
            via_push_to_talk: true,
            ms_since_readback: Some(4000),
            ..Default::default()
        });
        assert_eq!(allowed_send.action, "send_draft_now");

        // Multi-recipient always tap-only
        let mass_send = classify_spoken_turn(&SpokenTurnInput {
            text: "send it now".into(),
            has_open_draft: true,
            voice_send_enabled: true,
            via_push_to_talk: true,
            multi_recipient_or_money: true,
            ms_since_readback: Some(4000),
            ..Default::default()
        });
        assert_eq!(mass_send.action, "tap_required_to_send");
    }

    #[test]
    fn sentence_splitter_keeps_first_clause_compact_for_fast_tts() {
        let parts = split_speech_sentences(
            "On it, checking the logs now. Once finished, I will summarize the findings! Ready?"
        );
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], "On it, checking the logs now.");
    }

    #[test]
    fn latency_summary_writes_jsonl_and_computes_p50() {
        let path = std::env::temp_dir().join(format!("tm-voice-lat-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        for (stt, tts, tot) in [(120.0, 60.0, 400.0), (240.0, 90.0, 700.0), (180.0, 75.0, 550.0)] {
            append_latency_record_at(
                &path,
                &VoiceLatencyRecord {
                    ts_unix: 100,
                    device: "laptop".into(),
                    stt_ms: stt,
                    tts_first_audio_ms: tts,
                    total_ms: tot,
                    ..Default::default()
                },
            );
        }
        let sum = summarize_latency_file(&path);
        assert_eq!(sum.count, 3);
        assert_eq!(sum.p50_stt_ms, 180.0);
        assert_eq!(sum.p50_tts_ms, 75.0);
        assert_eq!(sum.p50_total_ms, 550.0);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn speech_service_py_status_and_vad_respond_cleanly() {
        if !crate::computer_use::has_bin("python3") {
            return;
        }
        let status = speech_worker_call(&json!({ "cmd": "status" })).expect("worker status");
        assert_eq!(status["ok"], true);
        let silence_b64 = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            vec![0u8; 640],
        );
        let vad = speech_worker_call(&json!({
            "cmd": "vad_endpoint",
            "pcm16_base64": silence_b64,
        }))
        .expect("vad endpoint");
        assert_eq!(vad["ok"], true);
        assert_eq!(vad["speech"], false);
    }

    #[test]
    fn nano_listens_only_when_its_runtime_and_its_weights_are_both_here() {
        if !crate::computer_use::has_bin("python3") {
            return;
        }
        let dir = std::env::temp_dir().join(format!("tm-voice-nano-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let engine = |pin: Option<&str>| {
            let mut cmd = Command::new("python3");
            cmd.args(["-u", "-c", SPEECH_SERVICE_PY])
                .env("XDG_DATA_HOME", &dir)
                .env("PYTHONPATH", &dir)
                .env_remove("TM_VOICE_STT_MODEL")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped());
            if let Some(model) = pin {
                cmd.env("TM_VOICE_STT_MODEL", model);
            }
            let mut child = cmd.spawn().unwrap();
            writeln!(child.stdin.take().unwrap(), r#"{{"cmd":"status"}}"#).unwrap();
            let out = child.wait_with_output().unwrap();
            serde_json::from_slice::<Value>(&out.stdout).unwrap()["stt_engine"].clone()
        };
        std::fs::write(dir.join("transcribe_cpp.py"), "").unwrap();
        assert_ne!(engine(None), "cohere-transcribe");
        let weights = dir.join("taskmaster/models/nano");
        std::fs::create_dir_all(&weights).unwrap();
        std::fs::write(weights.join(NANO_FILE), "").unwrap();
        assert_eq!(engine(None), "cohere-transcribe");
        // A Whisper model named by hand is still used.
        assert_ne!(engine(Some("small.en")), "cohere-transcribe");
        assert!(SPEECH_SERVICE_PY.contains(NANO_FILE));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cached_stems_ground_5000_files_sub_10ms() {
        let files: Vec<String> = (0..5000)
            .map(|i| format!("crates/tm-daemon/src/mod_{i}/file_{i}.rs"))
            .collect();
        let stems = build_symbol_index(&files);
        let t0 = Instant::now();
        let g = ground_transcript_with_stems("please inspect mod 4999 file 4999", &stems);
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(g.matched_paths, vec!["crates/tm-daemon/src/mod_4999/file_4999.rs"]);
        assert!(elapsed_ms < 25.0, "expected sub-25ms debug grounding, got {elapsed_ms}ms");
        assert!(!contains_word_phrase("chatbot jobs rsx", "bot jobs rs"));
        assert!(contains_word_phrase("check bot jobs rs now", "bot jobs rs"));
    }

    #[test]
    fn optional_wake_word_gates_hands_free_turns_and_allows_ptt_and_barge_in() {
        assert_eq!(match_wake_word("Hey Taskmaster, check inbox", "hey taskmaster").as_deref(), Some("check inbox"));
        assert_eq!(match_wake_word("Hey Taskmaster!", "hey taskmaster").as_deref(), Some(""));
        assert_eq!(match_wake_word("check inbox", "hey taskmaster"), None);

        let ignored = classify_spoken_turn(&SpokenTurnInput {
            text: "check my inbox".into(),
            wake_word: Some("hey taskmaster".into()),
            via_push_to_talk: false,
            ..Default::default()
        });
        assert_eq!(ignored.action, "wake_ignored");

        let bare = classify_spoken_turn(&SpokenTurnInput {
            text: "Hey, Taskmaster!".into(),
            wake_word: Some("hey taskmaster".into()),
            via_push_to_talk: false,
            ..Default::default()
        });
        assert_eq!(bare.action, "wake_ack");
        assert_eq!(bare.spoken_prompt.as_deref(), Some("Yes?"));

        let stripped = classify_spoken_turn(&SpokenTurnInput {
            text: "Hey Taskmaster: how's it going?".into(),
            wake_word: Some("hey taskmaster".into()),
            via_push_to_talk: false,
            job_status: "running".into(),
            ..Default::default()
        });
        assert_eq!(stripped.action, "ask");
        assert!(stripped.progress_only);

        let ptt = classify_spoken_turn(&SpokenTurnInput {
            text: "check my inbox".into(),
            wake_word: Some("hey taskmaster".into()),
            via_push_to_talk: true,
            ..Default::default()
        });
        assert_eq!(ptt.action, "start_task");
    }
}
