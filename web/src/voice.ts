import { api } from "./api";

export type VoicePhase = "idle" | "listening" | "processing" | "speaking";

export interface VoiceCallbacks {
  onPhase?: (phase: VoicePhase) => void;
  onLevel?: (level: number) => void;
  onInterim?: (text: string) => void;
  onTranscript?: (text: string) => void;
  onError?: (message: string) => void;
}

interface SpeechRecognitionAlternativeLike {
  transcript: string;
}

interface SpeechRecognitionResultLike {
  isFinal: boolean;
  length: number;
  [index: number]: SpeechRecognitionAlternativeLike;
}

interface SpeechRecognitionEventLike {
  resultIndex: number;
  results: {
    length: number;
    [index: number]: SpeechRecognitionResultLike;
  };
}

interface SpeechRecognitionLike {
  continuous: boolean;
  interimResults: boolean;
  lang: string;
  onresult: ((ev: SpeechRecognitionEventLike) => void) | null;
  onerror: ((ev: { error?: string }) => void) | null;
  onend: (() => void) | null;
  start: () => void;
  stop: () => void;
  abort: () => void;
}

/** Strip markdown noise so spoken replies sound natural without reading asterisks or URLs aloud. */
export function stripMarkdownForSpeech(raw: string): string {
  return raw
    .replace(/```[\s\S]*?```/g, " Code block omitted. ")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/!\[([^\]]*)\]\([^)]+\)/g, "$1")
    .replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
    .replace(/^\s{0,3}#{1,6}\s+/gm, "")
    .replace(/[*_~>]+/g, " ")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, 1800);
}

function blobToBase64(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onloadend = () => resolve(String(reader.result ?? ""));
    reader.onerror = () => reject(reader.error ?? new Error("FileReader failed"));
    reader.readAsDataURL(blob);
  });
}

/**
 * Full-duplex Web Audio + Server/Browser STT & TTS controller.
 * Drives live RMS levels (`onLevel`) for the 3D Dots Orb during both user speech and bot playback,
 * with automatic barge-in cancellation when the user interrupts.
 */
export class VoiceController {
  private phase: VoicePhase = "idle";
  private callbacks: VoiceCallbacks;
  private audioCtx: AudioContext | null = null;
  private levelRaf: number | null = null;
  private activeSource: AudioBufferSourceNode | null = null;
  private fallbackSpeechTimer: number | null = null;

  private micStream: MediaStream | null = null;
  private recorder: MediaRecorder | null = null;
  private chunks: BlobPart[] = [];
  private recognition: SpeechRecognitionLike | null = null;
  private browserFinalText = "";
  private browserInterimText = "";
  private continuousVad = false;
  private heardSpeechInUtterance = false;
  private silenceSince = 0;

  constructor(callbacks: VoiceCallbacks = {}) {
    this.callbacks = callbacks;
  }

  setCallbacks(callbacks: VoiceCallbacks) {
    this.callbacks = callbacks;
  }

  getPhase(): VoicePhase {
    return this.phase;
  }

  private setPhase(next: VoicePhase) {
    if (this.phase !== next) {
      this.phase = next;
      this.callbacks.onPhase?.(next);
    }
  }

  private emitLevel(level: number) {
    this.callbacks.onLevel?.(Math.max(0, Math.min(1, level)));
  }

  private ensureAudioContext(): AudioContext | null {
    if (typeof window === "undefined") return null;
    const Ctor =
      window.AudioContext ||
      (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!Ctor) return null;
    if (!this.audioCtx || this.audioCtx.state === "closed") {
      this.audioCtx = new Ctor();
    }
    if (this.audioCtx.state === "suspended") {
      void this.audioCtx.resume().catch(() => {});
    }
    return this.audioCtx;
  }

  private stopMeter() {
    if (this.levelRaf !== null) {
      window.cancelAnimationFrame(this.levelRaf);
      this.levelRaf = null;
    }
    this.emitLevel(0);
  }

  private startAnalyserMeter(analyser: AnalyserNode, onSample?: (rms: number) => void) {
    this.stopMeter();
    const bins = new Uint8Array(analyser.fftSize);
    const loop = () => {
      analyser.getByteTimeDomainData(bins);
      let sum = 0;
      for (let i = 0; i < bins.length; i++) {
        const v = (bins[i]! - 128) / 128;
        sum += v * v;
      }
      const rms = Math.min(1, Math.sqrt(sum / bins.length) * 3.4);
      this.emitLevel(rms);
      onSample?.(rms);
      this.levelRaf = window.requestAnimationFrame(loop);
    };
    this.levelRaf = window.requestAnimationFrame(loop);
  }

  /** Immediately stop any bot TTS playback (barge-in or cancel). */
  stopSpeaking() {
    if (this.activeSource) {
      try {
        this.activeSource.onended = null;
        this.activeSource.stop();
        this.activeSource.disconnect();
      } catch {
        // Ignore already stopped source
      }
      this.activeSource = null;
    }
    if (this.fallbackSpeechTimer !== null) {
      window.clearInterval(this.fallbackSpeechTimer);
      this.fallbackSpeechTimer = null;
    }
    if (typeof window !== "undefined" && "speechSynthesis" in window) {
      try {
        window.speechSynthesis.cancel();
      } catch {
        // Ignore
      }
    }
    if (this.phase === "speaking") {
      this.stopMeter();
      this.setPhase("idle");
    }
  }

  async speak(text: string, opts?: { voice?: string; botId?: string }): Promise<void> {
    const clean = stripMarkdownForSpeech(text);
    if (!clean) return;

    this.stopSpeaking();
    this.setPhase("speaking");

    try {
      const wavBlob = await api.computerVoiceSpeak({
        text: clean,
        voice: opts?.voice,
        bot_id: opts?.botId,
      });
      if (this.phase !== "speaking") return;
      const ctx = this.ensureAudioContext();
      if (ctx) {
        const buf = await ctx.decodeAudioData(await wavBlob.arrayBuffer());
        if (this.phase !== "speaking") return;
        const src = ctx.createBufferSource();
        src.buffer = buf;
        const analyser = ctx.createAnalyser();
        analyser.fftSize = 256;
        src.connect(analyser);
        analyser.connect(ctx.destination);
        this.activeSource = src;
        this.startAnalyserMeter(analyser);
        await new Promise<void>((resolve) => {
          src.onended = () => resolve();
          src.start(0);
        });
        if (this.activeSource === src) {
          this.activeSource = null;
          this.stopMeter();
          this.setPhase("idle");
        }
        return;
      }
    } catch {
      // Fall back to browser speechSynthesis cleanly when server TTS is unconfigured.
    }

    if (typeof window === "undefined" || !("speechSynthesis" in window)) {
      this.setPhase("idle");
      return;
    }

    await new Promise<void>((resolve) => {
      try {
        const utter = new SpeechSynthesisUtterance(clean);
        utter.rate = 1.04;
        const started = performance.now();
        this.fallbackSpeechTimer = window.setInterval(() => {
          const t = (performance.now() - started) * 0.012;
          this.emitLevel(0.28 + Math.abs(Math.sin(t)) * 0.45);
        }, 45);
        const done = () => {
          if (this.fallbackSpeechTimer !== null) {
            window.clearInterval(this.fallbackSpeechTimer);
            this.fallbackSpeechTimer = null;
          }
          this.emitLevel(0);
          if (this.phase === "speaking") this.setPhase("idle");
          resolve();
        };
        utter.onend = done;
        utter.onerror = done;
        window.speechSynthesis.speak(utter);
      } catch {
        this.setPhase("idle");
        resolve();
      }
    });
  }

  /** Start microphone capture (push-to-talk or hands-free `autoVad` silence cutoff). */
  async startListening(opts?: { autoVad?: boolean }): Promise<void> {
    this.stopSpeaking();
    await this.abortListening();

    this.continuousVad = Boolean(opts?.autoVad);
    this.heardSpeechInUtterance = false;
    this.silenceSince = 0;
    this.browserFinalText = "";
    this.browserInterimText = "";

    const win = window as unknown as {
      SpeechRecognition?: new () => SpeechRecognitionLike;
      webkitSpeechRecognition?: new () => SpeechRecognitionLike;
    };
    const SR = win.SpeechRecognition || win.webkitSpeechRecognition;

    let stream: MediaStream | null = null;
    try {
      if (navigator.mediaDevices?.getUserMedia) {
        stream = await navigator.mediaDevices.getUserMedia({ audio: true });
      }
    } catch (err) {
      if (!SR) {
        this.callbacks.onError?.(
          err instanceof Error ? err.message : "Microphone access unavailable",
        );
        this.setPhase("idle");
        return;
      }
    }

    this.micStream = stream;
    this.setPhase("listening");

    if (SR) {
      try {
        const rec = new SR();
        rec.continuous = true;
        rec.interimResults = true;
        rec.lang = navigator.language || "en-US";
        rec.onresult = (ev) => {
          let finalTxt = "";
          let interimTxt = "";
          for (let i = 0; i < ev.results.length; i++) {
            const res = ev.results[i];
            const piece = res?.[0]?.transcript ?? "";
            if (res?.isFinal) finalTxt += ` ${piece}`;
            else interimTxt += ` ${piece}`;
          }
          this.browserFinalText = finalTxt.trim();
          this.browserInterimText = interimTxt.trim();
          const combined = [this.browserFinalText, this.browserInterimText].filter(Boolean).join(" ").trim();
          if (combined) {
            this.heardSpeechInUtterance = true;
            this.callbacks.onInterim?.(combined);
          }
        };
        rec.onerror = () => {};
        rec.start();
        this.recognition = rec;
      } catch {
        this.recognition = null;
      }
    }

    if (stream) {
      const ctx = this.ensureAudioContext();
      if (ctx) {
        const src = ctx.createMediaStreamSource(stream);
        const analyser = ctx.createAnalyser();
        analyser.fftSize = 256;
        src.connect(analyser);
        this.startAnalyserMeter(analyser, (rms) => {
          if (!this.continuousVad) return;
          const now = performance.now();
          if (rms > 0.08) {
            this.heardSpeechInUtterance = true;
            this.silenceSince = 0;
          } else if (this.heardSpeechInUtterance) {
            if (this.silenceSince === 0) this.silenceSince = now;
            else if (now - this.silenceSince > 1450 && this.phase === "listening") {
              this.silenceSince = 0;
              void this.stopListening();
            }
          }
        });
      }

      if (typeof MediaRecorder !== "undefined") {
        try {
          this.chunks = [];
          const mime = MediaRecorder.isTypeSupported("audio/webm;codecs=opus")
            ? "audio/webm;codecs=opus"
            : MediaRecorder.isTypeSupported("audio/webm")
              ? "audio/webm"
              : "";
          const mr = mime ? new MediaRecorder(stream, { mimeType: mime }) : new MediaRecorder(stream);
          mr.ondataavailable = (ev) => {
            if (ev.data.size > 0) this.chunks.push(ev.data);
          };
          mr.start(250);
          this.recorder = mr;
        } catch {
          this.recorder = null;
        }
      }
    }
  }

  /** Stop capturing audio, transcribe via Whisper/Gemini/SpeechRecognition, and invoke `onTranscript`. */
  async stopListening(): Promise<string> {
    if (this.phase !== "listening") return "";
    this.setPhase("processing");
    this.stopMeter();

    const sr = this.recognition;
    this.recognition = null;
    if (sr) {
      try {
        sr.stop();
      } catch {
        // Ignore
      }
    }

    let recordedBlob: Blob | null = null;
    const mr = this.recorder;
    this.recorder = null;
    if (mr && mr.state !== "inactive") {
      recordedBlob = await new Promise<Blob>((resolve) => {
        mr.onstop = () => {
          resolve(new Blob(this.chunks, { type: mr.mimeType || "audio/webm" }));
        };
        try {
          mr.stop();
        } catch {
          resolve(new Blob(this.chunks, { type: "audio/webm" }));
        }
      });
    }
    this.chunks = [];

    if (this.micStream) {
      this.micStream.getTracks().forEach((t) => t.stop());
      this.micStream = null;
    }

    const browserFallback = [this.browserFinalText, this.browserInterimText]
      .filter(Boolean)
      .join(" ")
      .trim();

    let text = browserFallback;
    if (!text && recordedBlob && recordedBlob.size > 512) {
      try {
        const b64 = await blobToBase64(recordedBlob);
        const mime = recordedBlob.type || "audio/webm";
        const ext = mime.includes("ogg") ? "ogg" : mime.includes("wav") ? "wav" : "webm";
        const res = await api.computerVoiceTranscribe({
          audio_base64: b64,
          mime,
          filename: `voice.${ext}`,
        });
        if (res.text?.trim()) {
          text = res.text.trim();
        }
      } catch (err) {
        if (!browserFallback) {
          this.callbacks.onError?.(err instanceof Error ? err.message : String(err));
        }
      }
    }

    this.setPhase("idle");
    if (text) {
      this.callbacks.onTranscript?.(text);
    }
    return text;
  }

  async abortListening() {
    this.stopMeter();
    if (this.recognition) {
      try {
        this.recognition.abort();
      } catch {
        // Ignore
      }
      this.recognition = null;
    }
    if (this.recorder && this.recorder.state !== "inactive") {
      try {
        this.recorder.stop();
      } catch {
        // Ignore
      }
    }
    this.recorder = null;
    this.chunks = [];
    if (this.micStream) {
      this.micStream.getTracks().forEach((t) => t.stop());
      this.micStream = null;
    }
    if (this.phase === "listening" || this.phase === "processing") {
      this.setPhase("idle");
    }
  }

  dispose() {
    this.stopSpeaking();
    void this.abortListening();
    if (this.audioCtx && this.audioCtx.state !== "closed") {
      void this.audioCtx.close().catch(() => {});
      this.audioCtx = null;
    }
  }
}
