//! Offline speech-to-text: finds a local `whisper.cpp` (`whisper-cli`, `whisper-cpp`), or the
//! `whisper` / `faster-whisper` Python CLIs, plus a ggml model under
//! `$XDG_DATA_HOME/taskmaster/models/whisper`, and transcribes audio with them when no cloud
//! key is configured. Audio is converted to 16 kHz mono WAV with `ffmpeg` when it is present.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;

const ENGINES: [&str; 4] = ["whisper-cli", "whisper-cpp", "faster-whisper", "whisper"];

#[derive(Debug, Clone, Serialize)]
pub struct VoiceStatus {
    pub engine: Option<String>,
    pub model: Option<String>,
    pub models_dir: String,
    pub models: Vec<String>,
    pub ffmpeg: bool,
    pub tts: Option<String>,
    pub ready: bool,
}

pub fn models_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("taskmaster").join("models").join("whisper")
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
    let engine = find_engine();
    let model = models.first().map(|p| p.display().to_string());
    // The Python CLIs download their own models.
    let self_models = matches!(engine.as_deref(), Some("faster-whisper" | "whisper"));
    let tts = ["espeak-ng", "espeak"].iter().find(|b| crate::computer_use::has_bin(b)).map(|b| (*b).to_string());
    VoiceStatus {
        ready: engine.is_some() && (model.is_some() || self_models),
        engine,
        model,
        models_dir: dir.display().to_string(),
        models: models.iter().filter_map(|p| p.file_name()?.to_str().map(str::to_string)).collect(),
        ffmpeg: crate::computer_use::has_bin("ffmpeg"),
        tts,
    }
}

/// Transcribe with a local engine. `None` when no engine or model is installed, or it printed nothing.
pub fn transcribe_local(bytes: &[u8], filename: &str) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let engine = find_engine()?;
    let model = list_models(&models_dir()).into_iter().next();
    let self_models = matches!(engine.as_str(), "faster-whisper" | "whisper");
    if model.is_none() && !self_models {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("tm-whisper-{}", crate::secret::random_hex(4).unwrap_or_else(|_| "0".into())));
    std::fs::create_dir_all(&dir).ok()?;
    let ext = Path::new(filename).extension().and_then(|e| e.to_str()).filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric())).unwrap_or("webm");
    let input = dir.join(format!("in.{ext}"));
    std::fs::write(&input, bytes).ok()?;
    let wav = dir.join("in16k.wav");
    let converted = crate::computer_use::has_bin("ffmpeg")
        && std::process::Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-i"])
            .arg(&input)
            .args(["-ar", "16000", "-ac", "1"])
            .arg(&wav)
            .stdin(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
    let audio = if converted { wav } else { input };

    let out = match engine.as_str() {
        "whisper-cli" | "whisper-cpp" => {
            let mut cmd = std::process::Command::new(&engine);
            cmd.arg("-m").arg(model.as_ref()?).arg("-f").arg(&audio).args(["-nt", "-np"]);
            run_capped(cmd)
        }
        "faster-whisper" => {
            let mut cmd = std::process::Command::new(&engine);
            cmd.arg(&audio).args(["--output_format", "txt", "--output_dir"]).arg(&dir);
            run_capped(cmd);
            read_txt(&dir)
        }
        _ => {
            let mut cmd = std::process::Command::new(&engine);
            cmd.arg(&audio).args(["--output_format", "txt", "--output_dir"]).arg(&dir);
            run_capped(cmd);
            read_txt(&dir)
        }
    };
    let _ = std::fs::remove_dir_all(&dir);
    let text = clean_transcript(&out?);
    (!text.is_empty()).then_some(text)
}

fn read_txt(dir: &Path) -> Option<String> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|e| e.path().extension().is_some_and(|x| x == "txt"))
        .and_then(|e| std::fs::read_to_string(e.path()).ok())
}

fn run_capped(mut cmd: std::process::Command) -> Option<String> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let deadline = std::time::Instant::now() + Duration::from_secs(90);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(60)),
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
        if t.is_empty() || t.eq_ignore_ascii_case("[BLANK_AUDIO]") || t.eq_ignore_ascii_case("(silence)") {
            continue;
        }
        parts.push(t);
    }
    parts.join(" ")
}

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
        let names: Vec<_> = list_models(&dir).iter().filter_map(|p| p.file_name()?.to_str().map(str::to_string)).collect();
        assert_eq!(names, ["ggml-tiny.bin", "ggml-large.bin"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
