#!/usr/bin/env python3
"""
Resident local speech worker for Taskmaster (`faster-whisper` STT + Silero VAD + Kokoro-82M TTS).

Communicates over newline-delimited JSON on stdin/stdout so models stay warm across turns.
All heavy imports (`faster_whisper`, `ctranslate2`, `kokoro_onnx`, `kokoro`, `torch`, `numpy`)
are loaded lazily so status probes and lightweight energy-VAD fallbacks stay dependency-free.
"""

from __future__ import annotations

import array
import base64
import importlib.util
import io
import json
import math
import os
import sys
import time
import wave
from pathlib import Path
from typing import Any, Optional

DEFAULT_STT_MODEL = os.environ.get("TM_VOICE_STT_MODEL", "small.en")
DEFAULT_VOICE = os.environ.get("TM_VOICE_TTS_VOICE", "af_heart")

_STT_MODEL: Any = None
_STT_NAME: Optional[str] = None
_KOKORO_INSTANCE: Any = None
_KOKORO_MODE: Optional[str] = None
_VAD_MODEL: Any = None
_MOD_CACHE: dict[str, bool] = {}


def _has_mod(name: str) -> bool:
    cached = _MOD_CACHE.get(name)
    if cached is not None:
        return cached
    found = importlib.util.find_spec(name) is not None
    _MOD_CACHE[name] = found
    return found


def _data_models_dir(subdir: str) -> Path:
    base = os.environ.get("XDG_DATA_HOME")
    if base:
        root = Path(base)
    else:
        root = Path.home() / ".local" / "share"
    return root / "taskmaster" / "models" / subdir


def _cuda_available() -> bool:
    if _has_mod("ctranslate2"):
        try:
            import ctranslate2  # type: ignore

            return int(ctranslate2.get_cuda_device_count()) > 0
        except Exception:
            pass
    if _has_mod("torch"):
        try:
            import torch  # type: ignore

            return bool(torch.cuda.is_available())
        except Exception:
            pass
    return False


def _find_kokoro_files() -> tuple[Optional[Path], Optional[Path]]:
    kdir = _data_models_dir("kokoro")
    if not kdir.is_dir():
        return None, None
    onnx = None
    for cand in ("kokoro-v1.0.onnx", "kokoro-v1.0.int8.onnx", "kokoro-v0_19.onnx"):
        p = kdir / cand
        if p.is_file():
            onnx = p
            break
    if onnx is None:
        onnx_list = sorted(kdir.glob("*.onnx"))
        if onnx_list:
            onnx = onnx_list[0]
    voices = None
    for cand in ("voices-v1.0.bin", "voices.bin", "voices.json"):
        p = kdir / cand
        if p.is_file():
            voices = p
            break
    if voices is None:
        v_list = sorted(list(kdir.glob("voices*.bin")) + list(kdir.glob("voices*.json")))
        if v_list:
            voices = v_list[0]
    return onnx, voices


def _pcm16_rms(raw_pcm: bytes) -> float:
    if len(raw_pcm) < 2:
        return 0.0
    samples = array.array("h")
    usable = len(raw_pcm) - (len(raw_pcm) % 2)
    samples.frombytes(raw_pcm[:usable])
    if not samples:
        return 0.0
    acc = 0.0
    for s in samples:
        acc += float(s) * float(s)
    return math.sqrt(acc / len(samples)) / 32768.0


def _encode_wav_pcm16(samples_pcm16: bytes, sample_rate: int = 24000) -> bytes:
    buf = io.BytesIO()
    with wave.open(buf, "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(sample_rate)
        wf.writeframes(samples_pcm16)
    return buf.getvalue()


def _detect_status() -> dict[str, Any]:
    cuda = _cuda_available()
    has_fw = _has_mod("faster_whisper")
    has_vad = _has_mod("silero_vad") or (_data_models_dir("vad") / "silero_vad.onnx").is_file()
    onnx_file, voices_file = _find_kokoro_files()
    has_kokoro_onnx = _has_mod("kokoro_onnx") and onnx_file is not None and voices_file is not None
    has_kokoro_pkg = _has_mod("kokoro")
    tts_engine = "kokoro-onnx" if has_kokoro_onnx else ("kokoro" if has_kokoro_pkg else None)
    return {
        "ok": True,
        "cuda": cuda,
        "stt_engine": "faster-whisper" if has_fw else None,
        "stt_model": DEFAULT_STT_MODEL if has_fw else None,
        "tts_engine": tts_engine,
        "tts_model": "kokoro-82m" if tts_engine else None,
        "vad_engine": "silero-vad" if has_vad else "energy-vad",
        "loaded_stt": _STT_MODEL is not None,
        "loaded_tts": _KOKORO_INSTANCE is not None,
        "kokoro_model_dir": str(_data_models_dir("kokoro")),
    }


def _whisper(device: str, compute_type: str):
    """The copy on this computer first. Asking the model's website whether there is a newer one can wait
    for the best part of a minute on a slow connection, and it did so at the first word of every start."""
    from faster_whisper import WhisperModel  # type: ignore

    try:
        return WhisperModel(DEFAULT_STT_MODEL, device=device, compute_type=compute_type, local_files_only=True)
    except Exception:
        return WhisperModel(DEFAULT_STT_MODEL, device=device, compute_type=compute_type)


def _load_stt():
    global _STT_MODEL, _STT_NAME
    if _STT_MODEL is not None:
        return _STT_MODEL, _STT_NAME
    if not _has_mod("faster_whisper"):
        return None, None
    cuda = _cuda_available()
    if cuda:
        try:
            _STT_MODEL = _whisper("cuda", "int8_float16")
            _STT_NAME = DEFAULT_STT_MODEL
            return _STT_MODEL, _STT_NAME
        except Exception:
            pass
    _STT_MODEL = _whisper("cpu", "int8")
    _STT_NAME = DEFAULT_STT_MODEL
    return _STT_MODEL, _STT_NAME


def _decode_audio_16k(audio_path: str):
    """Decode WAV/audio into 16 kHz mono float32 numpy array without relying on PyAV's metadata_errors kwarg."""
    import numpy as np  # type: ignore

    # Fast zero-dependency path for PCM WAV (what Web AudioWorklet & mobile send).
    try:
        with wave.open(audio_path, "rb") as wf:
            n_channels = wf.getnchannels()
            sampwidth = wf.getsampwidth()
            sr = wf.getframerate()
            frames = wf.readframes(wf.getnframes())
        if sampwidth == 2 and frames:
            audio = np.frombuffer(frames, dtype="<i2").astype(np.float32) / 32768.0
            if n_channels > 1:
                audio = audio.reshape(-1, n_channels).mean(axis=1)
            if sr != 16000 and len(audio) > 1:
                target_len = max(1, int(round(len(audio) * 16000.0 / float(sr))))
                xp = np.linspace(0.0, 1.0, num=len(audio), endpoint=False)
                x = np.linspace(0.0, 1.0, num=target_len, endpoint=False)
                audio = np.interp(x, xp, audio).astype(np.float32)
            return audio
    except Exception:
        pass

    # Fallback via soundfile for FLAC/OGG/non-PCM WAV.
    if _has_mod("soundfile"):
        try:
            import soundfile as sf  # type: ignore

            data, sr = sf.read(audio_path, dtype="float32", always_2d=False)
            audio = np.asarray(data, dtype=np.float32)
            if audio.ndim > 1:
                audio = audio.mean(axis=1)
            if sr != 16000 and len(audio) > 1:
                target_len = max(1, int(round(len(audio) * 16000.0 / float(sr))))
                xp = np.linspace(0.0, 1.0, num=len(audio), endpoint=False)
                x = np.linspace(0.0, 1.0, num=target_len, endpoint=False)
                audio = np.interp(x, xp, audio).astype(np.float32)
            return audio
        except Exception:
            pass

    # Fallback via PyAV without the removed `metadata_errors` kwarg (compatible with PyAV 14-19+).
    if _has_mod("av"):
        try:
            import av  # type: ignore

            resampler = av.audio.resampler.AudioResampler(format="s16", layout="mono", rate=16000)
            parts = []
            with av.open(audio_path, mode="r") as container:
                stream = next((s for s in container.streams if s.type == "audio"), None)
                if stream is not None:
                    for frame in container.decode(stream):
                        for resampled in resampler.resample(frame):
                            arr = resampled.to_ndarray()
                            parts.append(arr.reshape(-1).astype(np.float32) / 32768.0)
                    for resampled in resampler.resample(None):
                        arr = resampled.to_ndarray()
                        parts.append(arr.reshape(-1).astype(np.float32) / 32768.0)
            if parts:
                return np.concatenate(parts)
        except Exception:
            pass

    return str(audio_path)


def _handle_transcribe(req: dict[str, Any]) -> dict[str, Any]:
    t0 = time.perf_counter()
    audio_path = req.get("audio_path")
    if not audio_path or not Path(audio_path).is_file():
        return {"ok": False, "error": "audio_path missing or unreadable"}

    model, model_name = _load_stt()
    if model is None:
        return {"ok": False, "error": "faster-whisper not installed"}

    language = req.get("language") or "en"
    pre_trimmed = bool(req.get("pre_trimmed", False))
    use_vad = (not pre_trimmed) and (_has_mod("onnxruntime") or _has_mod("silero_vad"))
    audio_input = _decode_audio_16k(str(audio_path))

    t_stt = time.perf_counter()
    segments, _info = model.transcribe(
        audio_input,
        language=language,
        vad_filter=bool(use_vad),
        vad_parameters={"min_silence_duration_ms": 500, "speech_pad_ms": 240} if use_vad else None,
        # Five guesses instead of one cost about 30 ms on a graphics card and read a noisy voice better.
        beam_size=5 if getattr(getattr(model, "model", None), "device", "cpu") == "cuda" else 1,
        # Each thing said stands alone. Carrying the last one over makes noise repeat it.
        condition_on_previous_text=False,
    )
    text = " ".join(seg.text.strip() for seg in segments if getattr(seg, "text", "").strip()).strip()
    stt_ms = round((time.perf_counter() - t_stt) * 1000.0, 2)
    return {
        "ok": True,
        "text": text,
        "engine": "faster-whisper",
        "model": model_name,
        "vad_ms": 0.0,
        "stt_ms": stt_ms,
        "total_ms": round((time.perf_counter() - t0) * 1000.0, 2),
    }


def _load_kokoro():
    global _KOKORO_INSTANCE, _KOKORO_MODE
    if _KOKORO_INSTANCE is not None:
        return _KOKORO_INSTANCE, _KOKORO_MODE

    onnx_file, voices_file = _find_kokoro_files()
    if _has_mod("kokoro_onnx") and onnx_file is not None and voices_file is not None:
        from kokoro_onnx import Kokoro  # type: ignore

        _KOKORO_INSTANCE = Kokoro(str(onnx_file), str(voices_file))
        _KOKORO_MODE = "kokoro-onnx"
        return _KOKORO_INSTANCE, _KOKORO_MODE

    if _has_mod("kokoro"):
        from kokoro import KPipeline  # type: ignore

        _KOKORO_INSTANCE = KPipeline(lang_code="a")
        _KOKORO_MODE = "kokoro"
        return _KOKORO_INSTANCE, _KOKORO_MODE

    return None, None


def _handle_speak(req: dict[str, Any]) -> dict[str, Any]:
    text = str(req.get("text") or "").strip()
    if not text:
        return {"ok": False, "error": "text is required"}
    voice = str(req.get("voice") or DEFAULT_VOICE).strip() or DEFAULT_VOICE
    speed = float(req.get("speed") or 1.0)
    t0 = time.perf_counter()

    engine_inst, mode = _load_kokoro()
    if engine_inst is None:
        return {"ok": False, "error": "kokoro not installed"}

    import numpy as np  # type: ignore

    if mode == "kokoro-onnx":
        try:
            samples, sr = engine_inst.create(text, voice=voice, speed=speed, lang="en-us")
        except Exception:
            samples, sr = engine_inst.create(text, voice=DEFAULT_VOICE, speed=speed, lang="en-us")
        pcm = (np.clip(samples, -1.0, 1.0) * 32767.0).astype("<i2").tobytes()
        wav_bytes = _encode_wav_pcm16(pcm, sample_rate=int(sr or 24000))
    else:
        chunks = []
        for _gs, _ps, audio in engine_inst(text, voice=voice, speed=speed):
            chunks.append(np.asarray(audio, dtype=np.float32))
        if not chunks:
            return {"ok": False, "error": "kokoro yielded no audio"}
        merged = np.concatenate(chunks)
        pcm = (np.clip(merged, -1.0, 1.0) * 32767.0).astype("<i2").tobytes()
        wav_bytes = _encode_wav_pcm16(pcm, sample_rate=24000)

    synth_ms = round((time.perf_counter() - t0) * 1000.0, 2)
    return {
        "ok": True,
        "engine": mode,
        "model": "kokoro-82m",
        "synth_ms": synth_ms,
        "wav_base64": base64.b64encode(wav_bytes).decode("ascii"),
    }


def _handle_vad(req: dict[str, Any]) -> dict[str, Any]:
    t0 = time.perf_counter()
    b64 = str(req.get("pcm16_base64") or "").strip()
    if not b64:
        return {"ok": True, "speech": False, "prob": 0.0, "vad_ms": 0.0}
    raw = base64.b64decode(b64)
    rms = _pcm16_rms(raw)
    prob = min(1.0, rms * 6.5)
    return {
        "ok": True,
        "speech": prob >= 0.42,
        "prob": round(prob, 4),
        "vad_ms": round((time.perf_counter() - t0) * 1000.0, 2),
    }


def _handle_warmup(req: dict[str, Any]) -> dict[str, Any]:
    t0 = time.perf_counter()
    role = str(req.get("role") or "all").strip()
    if role in ("all", "stt"):
        _load_stt()
    if role in ("all", "tts"):
        _load_kokoro()
    st = _detect_status()
    st["warmup_ms"] = round((time.perf_counter() - t0) * 1000.0, 2)
    return st


def dispatch(req: dict[str, Any]) -> dict[str, Any]:
    cmd = str(req.get("cmd") or "").strip()
    if cmd in ("ping", "status"):
        return _detect_status()
    if cmd == "warmup":
        return _handle_warmup(req)
    if cmd == "transcribe":
        return _handle_transcribe(req)
    if cmd == "speak":
        return _handle_speak(req)
    if cmd == "vad_endpoint":
        return _handle_vad(req)
    return {"ok": False, "error": f"unknown speech command: {cmd}"}


def main() -> int:
    for line in sys.stdin:
        raw = line.strip()
        if not raw:
            continue
        try:
            req = json.loads(raw)
            if not isinstance(req, dict):
                resp = {"ok": False, "error": "request must be a JSON object"}
            else:
                resp = dispatch(req)
        except Exception as exc:
            resp = {"ok": False, "error": str(exc)}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
