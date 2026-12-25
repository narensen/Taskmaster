import { api } from "./api";
import { toast } from "./overlay";
import { splitSpeechSentences } from "./voiceRouting";

let localVoicePrompted = false;
let localVoiceInstalling = false;

async function runLocalVoiceInstall(): Promise<void> {
  if (localVoiceInstalling) return;
  localVoiceInstalling = true;
  try {
    const initial = await api.installLocalVoice();
    toast(
      "Installing local voice…",
      initial.message || "Setting up faster-whisper and kokoro-onnx in ~/.taskmaster/voice-venv.",
      12_000,
    );
    const deadline = Date.now() + 5 * 60_000;
    while (Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 3000));
      const st = await api.voiceStatus().catch(() => null);
      const state = st?.install?.state;
      if (state === "ready" || st?.ready) {
        toast("Local voice installed", "Offline Whisper and Kokoro are ready to use.", 8000);
        return;
      }
      if (state === "failed") {
        toast("Local voice install failed", st?.install?.message || "Could not install local voice packages.", 10_000);
        return;
      }
    }
    toast("Local voice install still running", "Check Settings → Voice in a minute for completion.", 8000);
  } catch (err) {
    toast("Local voice install failed", err instanceof Error ? err.message : String(err), 10_000);
  } finally {
    localVoiceInstalling = false;
  }
}

async function maybePromptLocalVoiceInstall(): Promise<void> {
  if (localVoicePrompted || localVoiceInstalling) return;
  localVoicePrompted = true;
  try {
    const st = await api.voiceStatus();
    if (st.ready || st.cloud_fallback_configured || st.install?.state === "installing" || st.install?.state === "ready") {
      return;
    }
    toast(
      "Install local voice?",
      "Offline Whisper + Kokoro aren't installed yet. Install them locally into ~/.taskmaster/voice-venv?",
      15_000,
      {
        action: {
          label: "Install",
          run: () => {
            void runLocalVoiceInstall();
          },
        },
      },
    );
  } catch {
    // Ignore status probe errors; voice capture continues with browser fallback.
  }
}

export type VoicePhase = "idle" | "listening" | "processing" | "speaking";

export interface VoiceCallbacks {
  onPhase?: (phase: VoicePhase) => void;
  onLevel?: (level: number) => void;
  onInterim?: (text: string) => void;
  onTranscript?: (text: string, meta?: { viaPushToTalk: boolean; cloudFallback: boolean }) => void;
  onFallbackChange?: (cloudFallback: boolean) => void;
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

const WORKLET_PROCESSOR_SRC = `
class TmPcmCaptureProcessor extends AudioWorkletProcessor {
  process(inputs) {
    const ch = inputs[0]?.[0];
    if (ch && ch.length > 0) {
      const copy = new Float32Array(ch.length);
      copy.set(ch);
      this.port.postMessage(copy, [copy.buffer]);
    }
    return true;
  }
}
registerProcessor('tm-pcm16-capture', TmPcmCaptureProcessor);
`;

const TRAILING_CONTINUATION_RE =
  /(?:,|\.\.\.|\b(?:and|or|but|so|because|with|for|to|in|on|of|the|a|an|that|which|who|um|uh|erm|like|actually|also|then|if|when|while|where|about|from|into|whether))\s*$/i;
const SHORT_TERMINAL_RE =
  /^(?:stop|cancel|yes|yeah|yep|no|nope|ok|okay|pause|resume|done|send|quit|exit|go|hello|hi|hey|thanks|thank you)$/i;

/**
 * Smart two-tier end-of-turn silence window:
 * - Short single commands end snappily (~750ms)
 * - Trailing continuation/filler words extend grace (~2150ms) so mid-sentence thinking pauses don't cut off
 * - Standard speech uses the configured base window (default 1300ms)
 */
export function computeSmartEndpointMs(baseMs: number, interimText: string): number {
  const clean = interimText.trim();
  if (!clean) return baseMs;
  if (SHORT_TERMINAL_RE.test(clean)) {
    return Math.min(baseMs, 750);
  }
  if (TRAILING_CONTINUATION_RE.test(clean)) {
    return Math.min(3000, Math.max(baseMs + 850, 2150));
  }
  return baseMs;
}

/** Strip markdown & URLs so spoken replies stay concise and natural aloud. */
export function stripMarkdownForSpeech(raw: string): string {
  return raw
    .replace(/```[\s\S]*?```/g, " Code block omitted. ")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/!\[([^\]]*)\]\([^)]+\)/g, "$1")
    .replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
    .replace(/https?:\/\/\S+/g, "link")
    .replace(/^\s{0,3}#{1,6}\s+/gm, "")
    .replace(/[*_~>]+/g, " ")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, 1800);
}

/** Resample float mono samples to 16 kHz and encode as a compact PCM16 RIFF/WAVE Blob. */
function encodePcm16WavBlob(chunks: Float32Array[], sourceRate: number): Blob {
  let totalLen = 0;
  for (const c of chunks) totalLen += c.length;
  const targetRate = 16000;
  const outLen = Math.max(1, Math.round((totalLen * targetRate) / Math.max(8000, sourceRate)));
  const merged = new Float32Array(totalLen);
  let off = 0;
  for (const c of chunks) {
    merged.set(c, off);
    off += c.length;
  }
  const pcmBytes = outLen * 2;
  const buf = new ArrayBuffer(44 + pcmBytes);
  const dv = new DataView(buf);
  const writeStr = (pos: number, s: string) => {
    for (let i = 0; i < s.length; i++) dv.setUint8(pos + i, s.charCodeAt(i));
  };
  writeStr(0, "RIFF");
  dv.setUint32(4, 36 + pcmBytes, true);
  writeStr(8, "WAVE");
  writeStr(12, "fmt ");
  dv.setUint32(16, 16, true);
  dv.setUint16(20, 1, true);
  dv.setUint16(22, 1, true);
  dv.setUint32(24, targetRate, true);
  dv.setUint32(28, targetRate * 2, true);
  dv.setUint16(32, 2, true);
  dv.setUint16(34, 16, true);
  writeStr(36, "data");
  dv.setUint32(40, pcmBytes, true);

  const ratio = totalLen / outLen;
  for (let i = 0; i < outLen; i++) {
    const srcIdx = Math.min(totalLen - 1, Math.floor(i * ratio));
    const sample = Math.max(-1, Math.min(1, merged[srcIdx] ?? 0));
    dv.setInt16(44 + i * 2, Math.round(sample * 32767), true);
  }
  return new Blob([buf], { type: "audio/wav" });
}

async function blobToBase64(blob: Blob): Promise<string> {
  const bytes = new Uint8Array(await blob.arrayBuffer());
  const parts: string[] = [];
  const step = 0x8000;
  for (let i = 0; i < bytes.length; i += step) {
    parts.push(String.fromCharCode(...bytes.subarray(i, i + step)));
  }
  return btoa(parts.join(""));
}

function trimSpeechChunks(
  chunks: Float32Array[],
  firstSpeechIdx: number,
  lastSpeechIdx: number,
  sourceRate: number,
): { chunks: Float32Array[]; trimmed: boolean } {
  if (firstSpeechIdx < 0 || lastSpeechIdx < firstSpeechIdx || chunks.length === 0) {
    return { chunks, trimmed: false };
  }
  const approxChunkSamples = Math.max(128, chunks[0]?.length || 128);
  const preChunks = Math.max(2, Math.round((sourceRate * 0.095) / approxChunkSamples));
  const postChunks = Math.max(2, Math.round((sourceRate * 0.085) / approxChunkSamples));
  const start = Math.max(0, firstSpeechIdx - preChunks);
  const end = Math.min(chunks.length, lastSpeechIdx + 1 + postChunks);
  if (start === 0 && end === chunks.length) {
    return { chunks, trimmed: false };
  }
  return { chunks: chunks.slice(start, end), trimmed: true };
}

function computeZeroCrossingRatio(samples: Float32Array): number {
  if (samples.length < 2) return 0;
  let crossings = 0;
  for (let i = 1; i < samples.length; i++) {
    if ((samples[i - 1]! >= 0 && samples[i]! < 0) || (samples[i - 1]! < 0 && samples[i]! >= 0)) {
      crossings += 1;
    }
  }
  return crossings / samples.length;
}

/**
 * Full-duplex Web AudioWorklet + Server/Local STT & streaming sentence Kokoro TTS controller.
 * - Captures 16 kHz mono WAV via `AudioWorkletNode` (zero ffmpeg transcode on local speech worker),
 *   falling back to `MediaRecorder` when AudioWorklet is unavailable.
 * - Replaces the old 1450 ms silence timer with 320 ms adaptive endpointing (`vadEndpointMs`).
 * - Supports `<150 ms` barge-in with speaker echo guard while TTS is playing.
 */
export class VoiceController {
  private phase: VoicePhase = "idle";
  private callbacks: VoiceCallbacks;
  private audioCtx: AudioContext | null = null;
  private workletLoaded = false;
  private workletLoadPromise: Promise<boolean> | null = null;
  private levelRaf: number | null = null;
  private activeSource: AudioBufferSourceNode | null = null;
  private activeSourceResolve: (() => void) | null = null;
  private activeAudioEl: HTMLAudioElement | null = null;
  private activeAudioUrl: string | null = null;
  private fallbackSpeechTimer: number | null = null;
  private playbackSeq = 0;
  /** Moves on with every start and stop, so a slow permission prompt cannot open a closed microphone. */
  private listenSeq = 0;
  private bargeInStream: MediaStream | null = null;
  private bargeInRaf: number | null = null;
  private bargeInHotFrames = 0;
  private bargeInPreRoll: Float32Array[] = [];
  private bargeInWorkletNode: AudioWorkletNode | null = null;
  private bargeInWorkletSource: MediaStreamAudioSourceNode | null = null;
  private bargeInMuteGain: GainNode | null = null;

  private micStream: MediaStream | null = null;
  private workletNode: AudioWorkletNode | null = null;
  private workletSource: MediaStreamAudioSourceNode | null = null;
  private workletSilenceGain: GainNode | null = null;
  private pcmChunks: Float32Array[] = [];
  private firstSpeechChunkIdx = -1;
  private lastSpeechChunkIdx = -1;
  private usedWorkletCapture = false;
  private serverTtsUnavailableUntil = 0;
  private serverSttUnavailableUntil = 0;
  private recorder: MediaRecorder | null = null;
  private chunks: BlobPart[] = [];
  private recognition: SpeechRecognitionLike | null = null;
  private browserFinalText = "";
  private browserInterimText = "";
  private browserSrError: string | null = null;
  private continuousVad = false;
  private autoStopOnSilence = true;
  private startedViaPushToTalk = true;
  private vadEndpointMs = 1300;
  private noiseFloor = 0.008;
  private heardSpeechInUtterance = false;
  private speechStartedAt = 0;
  private silenceSince = 0;
  private cloudFallback = false;

  constructor(callbacks: VoiceCallbacks = {}) {
    this.callbacks = callbacks;
  }

  setCallbacks(callbacks: VoiceCallbacks) {
    this.callbacks = callbacks;
  }

  setVadEndpointMs(ms: number) {
    this.vadEndpointMs = Math.max(450, Math.min(3000, ms || 1300));
  }

  getPhase(): VoicePhase {
    return this.phase;
  }

  private setCloudFallback(next: boolean) {
    if (this.cloudFallback !== next) {
      this.cloudFallback = next;
      this.callbacks.onFallbackChange?.(next);
    }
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
      this.workletLoaded = false;
      this.workletLoadPromise = null;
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

  private async ensureWorkletModule(ctx: AudioContext): Promise<boolean> {
    if (typeof AudioWorkletNode === "undefined" || !ctx.audioWorklet) return false;
    if (this.workletLoaded) return true;
    if (this.workletLoadPromise) return this.workletLoadPromise;
    const url = URL.createObjectURL(
      new Blob([WORKLET_PROCESSOR_SRC], { type: "application/javascript" }),
    );
    this.workletLoadPromise = ctx.audioWorklet
      .addModule(url)
      .then(() => {
        this.workletLoaded = true;
        return true;
      })
      .catch(() => false)
      .finally(() => {
        URL.revokeObjectURL(url);
        this.workletLoadPromise = null;
      });
    return this.workletLoadPromise;
  }

  private teardownBargeInNodes() {
    if (this.bargeInWorkletNode) {
      try {
        this.bargeInWorkletNode.port.onmessage = null;
        this.bargeInWorkletNode.disconnect();
      } catch {
        // Ignore
      }
      this.bargeInWorkletNode = null;
    }
    if (this.bargeInWorkletSource) {
      try {
        this.bargeInWorkletSource.disconnect();
      } catch {
        // Ignore
      }
      this.bargeInWorkletSource = null;
    }
    if (this.bargeInMuteGain) {
      try {
        this.bargeInMuteGain.disconnect();
      } catch {
        // Ignore
      }
      this.bargeInMuteGain = null;
    }
  }

  private stopBargeInMonitor() {
    if (this.bargeInRaf !== null) {
      window.cancelAnimationFrame(this.bargeInRaf);
      this.bargeInRaf = null;
    }
    this.teardownBargeInNodes();
    this.bargeInHotFrames = 0;
    this.bargeInPreRoll = [];
    if (this.bargeInStream) {
      this.bargeInStream.getTracks().forEach((t) => t.stop());
      this.bargeInStream = null;
    }
  }

  /** Monitor mic during playback so speaking stops TTS within <150ms and hands off the live mic stream cleanly. */
  private async startBargeInMonitor(seq: number) {
    this.stopBargeInMonitor();
    if (!this.continuousVad || !navigator.mediaDevices?.getUserMedia) return;
    try {
      const stream = await navigator.mediaDevices.getUserMedia({
        audio: {
          echoCancellation: true,
          noiseSuppression: true,
          autoGainControl: true,
        },
      });
      if (seq !== this.playbackSeq || this.phase !== "speaking") {
        stream.getTracks().forEach((t) => t.stop());
        return;
      }
      const ctx = this.ensureAudioContext();
      if (!ctx) {
        stream.getTracks().forEach((t) => t.stop());
        return;
      }
      this.bargeInStream = stream;

      const triggerBargeIn = () => {
        const handedStream = this.bargeInStream;
        const seedChunks = this.bargeInPreRoll.slice();
        this.bargeInStream = null;
        this.stopSpeaking();
        void this.startListening({
          autoVad: true,
          reuseStream: handedStream ?? undefined,
          seedPcmChunks: seedChunks,
        });
      };

      if (await this.ensureWorkletModule(ctx)) {
        if (seq !== this.playbackSeq || this.phase !== "speaking" || this.bargeInStream !== stream) {
          return;
        }
        const src = ctx.createMediaStreamSource(stream);
        const node = new AudioWorkletNode(ctx, "tm-pcm16-capture");
        const mute = ctx.createGain();
        mute.gain.value = 0;
        node.port.onmessage = (ev: MessageEvent<Float32Array>) => {
          if (seq !== this.playbackSeq || this.phase !== "speaking") return;
          const samples = ev.data;
          if (!samples || samples.length === 0) return;
          this.bargeInPreRoll.push(samples);
          if (this.bargeInPreRoll.length > 24) this.bargeInPreRoll.shift();
          let sum = 0;
          for (let i = 0; i < samples.length; i++) sum += samples[i]! * samples[i]!;
          const rms = Math.sqrt(sum / samples.length);
          const zcr = computeZeroCrossingRatio(samples);
          // Worklet 128-sample chunks fire every ~2.6ms; 6 hot speech-band frames ≈ 16ms sustained foreground voice.
          if (rms > 0.045 && zcr < 0.42) {
            this.bargeInHotFrames += 1;
            if (this.bargeInHotFrames >= 6) {
              triggerBargeIn();
            }
          } else {
            this.bargeInHotFrames = 0;
          }
        };
        src.connect(node);
        node.connect(mute);
        mute.connect(ctx.destination);
        this.bargeInWorkletSource = src;
        this.bargeInWorkletNode = node;
        this.bargeInMuteGain = mute;
        return;
      }

      const src = ctx.createMediaStreamSource(stream);
      const analyser = ctx.createAnalyser();
      analyser.fftSize = 256;
      src.connect(analyser);
      const bins = new Uint8Array(analyser.fftSize);
      const loop = () => {
        if (seq !== this.playbackSeq || this.phase !== "speaking") {
          this.stopBargeInMonitor();
          return;
        }
        analyser.getByteTimeDomainData(bins);
        let sum = 0;
        for (let i = 0; i < bins.length; i++) {
          const v = (bins[i]! - 128) / 128;
          sum += v * v;
        }
        const rms = Math.sqrt(sum / bins.length);
        // Echo guard threshold requires sustained foreground voice across ~2 animation frames (~33ms).
        if (rms > 0.065) {
          this.bargeInHotFrames += 1;
          if (this.bargeInHotFrames >= 3) {
            triggerBargeIn();
            return;
          }
        } else {
          this.bargeInHotFrames = 0;
        }
        this.bargeInRaf = window.requestAnimationFrame(loop);
      };
      this.bargeInRaf = window.requestAnimationFrame(loop);
    } catch {
      // Mic permission declined or unavailable during playback.
    }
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
    this.playbackSeq += 1;
    this.stopBargeInMonitor();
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
    if (this.activeAudioEl) {
      try {
        this.activeAudioEl.onended = null;
        this.activeAudioEl.onerror = null;
        this.activeAudioEl.pause();
        this.activeAudioEl.src = "";
      } catch {
        // Ignore
      }
      this.activeAudioEl = null;
    }
    if (this.activeAudioUrl) {
      URL.revokeObjectURL(this.activeAudioUrl);
      this.activeAudioUrl = null;
    }
    if (this.activeSourceResolve) {
      const done = this.activeSourceResolve;
      this.activeSourceResolve = null;
      done();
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

  private async playBlobViaAudioElement(blob: Blob, seq: number): Promise<void> {
    if (seq !== this.playbackSeq || this.phase !== "speaking") return;
    const url = URL.createObjectURL(blob);
    this.activeAudioUrl = url;
    const audio = new Audio(url);
    this.activeAudioEl = audio;
    const started = performance.now();
    this.fallbackSpeechTimer = window.setInterval(() => {
      const t = (performance.now() - started) * 0.014;
      this.emitLevel(0.28 + Math.abs(Math.sin(t)) * 0.48);
    }, 45);
    await new Promise<void>((resolve) => {
      const finish = () => {
        if (this.fallbackSpeechTimer !== null) {
          window.clearInterval(this.fallbackSpeechTimer);
          this.fallbackSpeechTimer = null;
        }
        this.emitLevel(0);
        if (this.activeAudioEl === audio) this.activeAudioEl = null;
        if (this.activeAudioUrl === url) {
          URL.revokeObjectURL(url);
          this.activeAudioUrl = null;
        }
        if (this.activeSourceResolve === finish) this.activeSourceResolve = null;
        resolve();
      };
      this.activeSourceResolve = finish;
      audio.onended = finish;
      audio.onerror = finish;
      audio.play().catch(finish);
    });
  }

  /** Stream speech sentence-by-sentence with parallel next-clause prefetch for fast TTFA. */
  async speak(text: string, opts?: { voice?: string; botId?: string; bargeInMonitor?: boolean }): Promise<void> {
    const clean = stripMarkdownForSpeech(text);
    if (!clean) return;

    this.stopSpeaking();
    const seq = this.playbackSeq;
    this.setPhase("speaking");
    if (opts?.bargeInMonitor ?? this.continuousVad) {
      void this.startBargeInMonitor(seq);
    }

    const sentences = splitSpeechSentences(clean);
    const speakStarted = performance.now();
    let firstAudioMs = 0;
    let lastTtsEngine: string | null = null;
    let usedCloud = false;
    let remainingSpeech = clean;

    const fetchChunk = (clause: string) =>
      api.computerVoiceSpeakMeta({
        text: clause,
        voice: opts?.voice,
        bot_id: opts?.botId,
      });

    try {
      const ctx = this.ensureAudioContext();
      if (ctx && ctx.state === "suspended") {
        await ctx.resume().catch(() => {});
      }
      if (sentences.length > 0 && Date.now() >= this.serverTtsUnavailableUntil) {
        const inflight = new Map<number, ReturnType<typeof fetchChunk>>();
        inflight.set(0, fetchChunk(sentences[0]!));
        if (sentences.length > 1) {
          inflight.set(1, fetchChunk(sentences[1]!));
        }
        for (let i = 0; i < sentences.length; i++) {
          remainingSpeech = sentences.slice(i).join(" ");
          if (seq !== this.playbackSeq || this.phase !== "speaking") return;
          const pending = inflight.get(i) ?? fetchChunk(sentences[i]!);
          inflight.delete(i);
          if (i + 2 < sentences.length && !inflight.has(i + 2)) {
            inflight.set(i + 2, fetchChunk(sentences[i + 2]!));
          }
          const res = await pending;
          if (seq !== this.playbackSeq || this.phase !== "speaking") return;
          lastTtsEngine = res.engine;
          if (res.cloudFallback) usedCloud = true;

          let playedViaWebAudio = false;
          if (ctx && ctx.state === "running") {
            try {
              const buf = await ctx.decodeAudioData(await res.blob.arrayBuffer());
              if (seq !== this.playbackSeq || this.phase !== "speaking") return;
              if (firstAudioMs === 0) {
                firstAudioMs = Math.round(performance.now() - speakStarted);
              }
              const src = ctx.createBufferSource();
              src.buffer = buf;
              const analyser = ctx.createAnalyser();
              analyser.fftSize = 256;
              src.connect(analyser);
              analyser.connect(ctx.destination);
              this.activeSource = src;
              this.startAnalyserMeter(analyser);
              await new Promise<void>((resolve) => {
                this.activeSourceResolve = resolve;
                src.onended = () => {
                  if (this.activeSourceResolve === resolve) this.activeSourceResolve = null;
                  resolve();
                };
                src.start(0);
              });
              if (this.activeSource === src) {
                this.activeSource = null;
                this.stopMeter();
              }
              playedViaWebAudio = true;
            } catch {
              playedViaWebAudio = false;
            }
          }
          if (!playedViaWebAudio) {
            if (firstAudioMs === 0) {
              firstAudioMs = Math.round(performance.now() - speakStarted);
            }
            await this.playBlobViaAudioElement(res.blob, seq);
          }
        }
        this.setCloudFallback(usedCloud);
        if (firstAudioMs > 0) {
          void api
            .recordVoiceLatency({
              ts_unix: Math.floor(Date.now() / 1000),
              device: "laptop",
              vad_ms: 0,
              stt_ms: 0,
              grounding_ms: 0,
              llm_first_sentence_ms: 0,
              tts_first_audio_ms: firstAudioMs,
              total_ms: firstAudioMs,
              tts_engine: lastTtsEngine,
              cloud_fallback: usedCloud,
            })
            .catch(() => {});
        }
        if (seq === this.playbackSeq && this.phase === "speaking") {
          this.stopBargeInMonitor();
          this.setPhase("idle");
        }
        return;
      }
    } catch {
      this.serverTtsUnavailableUntil = Date.now() + 8_000;
      // Fall back cleanly to browser Web Speech when server TTS cannot run.
    }

    if (typeof window === "undefined" || !("speechSynthesis" in window)) {
      this.stopBargeInMonitor();
      if (seq === this.playbackSeq) this.setPhase("idle");
      return;
    }

    await new Promise<void>((resolve) => {
      try {
        const utter = new SpeechSynthesisUtterance(remainingSpeech || clean);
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
          this.stopBargeInMonitor();
          if (seq === this.playbackSeq && this.phase === "speaking") this.setPhase("idle");
          resolve();
        };
        utter.onend = done;
        utter.onerror = done;
        window.speechSynthesis.cancel();
        window.speechSynthesis.resume();
        window.speechSynthesis.speak(utter);
      } catch {
        this.stopBargeInMonitor();
        if (seq === this.playbackSeq) this.setPhase("idle");
        resolve();
      }
    });
  }

  /** Start microphone capture via AudioWorklet PCM (or MediaRecorder fallback) + adaptive VAD. */
  async startListening(opts?: {
    autoVad?: boolean;
    autoStopOnSilence?: boolean;
    vadEndpointMs?: number;
    reuseStream?: MediaStream;
    seedPcmChunks?: Float32Array[];
  }): Promise<void> {
    void maybePromptLocalVoiceInstall();
    this.stopSpeaking();
    await this.abortListening();
    const seq = this.listenSeq;

    this.continuousVad = Boolean(opts?.autoVad);
    // Automatic silence detection is ON by default so users don't have to manually press Stop after speaking.
    this.autoStopOnSilence = opts?.autoStopOnSilence ?? true;
    this.startedViaPushToTalk = !this.continuousVad;
    if (opts?.vadEndpointMs !== undefined) {
      this.setVadEndpointMs(opts.vadEndpointMs);
    }
    this.noiseFloor = 0.008;
    this.heardSpeechInUtterance = Boolean(opts?.seedPcmChunks && opts.seedPcmChunks.length > 0);
    this.speechStartedAt = this.heardSpeechInUtterance ? performance.now() : 0;
    this.silenceSince = 0;
    this.browserFinalText = "";
    this.browserInterimText = "";
    this.browserSrError = null;
    this.pcmChunks = opts?.seedPcmChunks ? [...opts.seedPcmChunks] : [];
    this.firstSpeechChunkIdx = this.pcmChunks.length > 0 ? 0 : -1;
    this.lastSpeechChunkIdx = this.pcmChunks.length > 0 ? this.pcmChunks.length - 1 : -1;
    this.usedWorkletCapture = false;

    const win = window as unknown as {
      SpeechRecognition?: new () => SpeechRecognitionLike;
      webkitSpeechRecognition?: new () => SpeechRecognitionLike;
    };
    const SR = win.SpeechRecognition || win.webkitSpeechRecognition;

    let stream: MediaStream | null = opts?.reuseStream ?? null;
    try {
      if (!stream && navigator.mediaDevices?.getUserMedia) {
        stream = await navigator.mediaDevices.getUserMedia({
          audio: {
            echoCancellation: true,
            noiseSuppression: true,
            autoGainControl: true,
          },
        });
      }
    } catch (err) {
      if (seq !== this.listenSeq) return;
      if (!SR) {
        const raw = err instanceof Error ? err.message : "Microphone access unavailable";
        const isDenied =
          (err instanceof DOMException && err.name === "NotAllowedError") ||
          /not allowed|denied permission/i.test(raw);
        this.callbacks.onError?.(
          isDenied
            ? "Microphone permission was blocked. Allow mic access in your browser/app permissions (or update Taskmaster Desktop) and click Retry."
            : raw,
        );
        this.setPhase("idle");
        return;
      }
    }

    if (seq !== this.listenSeq) {
      stream?.getTracks().forEach((t) => t.stop());
      return;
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
          const combined = [this.browserFinalText, this.browserInterimText]
            .filter(Boolean)
            .join(" ")
            .trim();
          if (combined) {
            this.heardSpeechInUtterance = true;
            this.callbacks.onInterim?.(combined);
          }
        };
        rec.onerror = (ev) => {
          this.browserSrError = ev?.error || "speech-error";
        };
        rec.start();
        this.recognition = rec;
      } catch {
        this.recognition = null;
      }
    }

    if (stream) {
      const ctx = this.ensureAudioContext();
      let attachedWorklet = false;
      if (ctx && (await this.ensureWorkletModule(ctx))) {
        try {
          if (this.phase === "listening" && this.micStream === stream) {
            const src = ctx.createMediaStreamSource(stream);
            const node = new AudioWorkletNode(ctx, "tm-pcm16-capture");
            const mute = ctx.createGain();
            mute.gain.value = 0;
            node.port.onmessage = (ev: MessageEvent<Float32Array>) => {
              const samples = ev.data;
              if (!samples || samples.length === 0) return;
              const chunkIdx = this.pcmChunks.length;
              this.pcmChunks.push(samples);
              let sum = 0;
              for (let i = 0; i < samples.length; i++) sum += samples[i]! * samples[i]!;
              const rawRms = Math.sqrt(sum / samples.length);
              const zcr = computeZeroCrossingRatio(samples);
              const rms = Math.min(1, rawRms * 5.0);
              this.emitLevel(rms);
              // Adaptive noise floor tracks ambient room/fan hum so silence detection works on every mic.
              const speechThreshold = Math.max(0.011, Math.min(0.055, this.noiseFloor * 2.4 + 0.005));
              const speechLikely = rawRms > speechThreshold && zcr < 0.44;
              if (!speechLikely) {
                this.noiseFloor = this.noiseFloor * 0.96 + Math.min(rawRms, 0.025) * 0.04;
              }
              if (speechLikely) {
                if (this.firstSpeechChunkIdx < 0) this.firstSpeechChunkIdx = chunkIdx;
                this.lastSpeechChunkIdx = chunkIdx;
              }
              if (this.continuousVad || this.autoStopOnSilence) {
                const now = performance.now();
                if (speechLikely) {
                  if (!this.heardSpeechInUtterance) {
                    this.heardSpeechInUtterance = true;
                    this.speechStartedAt = now;
                  }
                  this.silenceSince = 0;
                } else if (this.heardSpeechInUtterance && now - this.speechStartedAt > 420) {
                  if (this.silenceSince === 0) this.silenceSince = now;
                  else {
                    const effectiveEndMs = computeSmartEndpointMs(
                      this.vadEndpointMs,
                      [this.browserFinalText, this.browserInterimText].filter(Boolean).join(" "),
                    );
                    if (now - this.silenceSince >= effectiveEndMs && this.phase === "listening") {
                      this.silenceSince = 0;
                      void this.stopListening();
                    }
                  }
                }
              }
            };
            src.connect(node);
            node.connect(mute);
            mute.connect(ctx.destination);
            this.workletSource = src;
            this.workletNode = node;
            this.workletSilenceGain = mute;
            this.usedWorkletCapture = true;
            attachedWorklet = true;
          }
        } catch {
          attachedWorklet = false;
        }
      }

      if (!attachedWorklet) {
        if (ctx) {
          const src = ctx.createMediaStreamSource(stream);
          const analyser = ctx.createAnalyser();
          analyser.fftSize = 256;
          src.connect(analyser);
          this.startAnalyserMeter(analyser, (rms) => {
            if (!this.continuousVad && !this.autoStopOnSilence) return;
            const now = performance.now();
            const speechThreshold = Math.max(0.055, Math.min(0.24, this.noiseFloor * 12 + 0.03));
            if (rms > speechThreshold) {
              if (!this.heardSpeechInUtterance) {
                this.heardSpeechInUtterance = true;
                this.speechStartedAt = now;
              }
              this.silenceSince = 0;
            } else {
              this.noiseFloor = this.noiseFloor * 0.96 + Math.min(rms / 5, 0.025) * 0.04;
              if (this.heardSpeechInUtterance && now - this.speechStartedAt > 420) {
                if (this.silenceSince === 0) this.silenceSince = now;
                else {
                  const effectiveEndMs = computeSmartEndpointMs(
                    this.vadEndpointMs,
                    [this.browserFinalText, this.browserInterimText].filter(Boolean).join(" "),
                  );
                  if (now - this.silenceSince >= effectiveEndMs && this.phase === "listening") {
                    this.silenceSince = 0;
                    void this.stopListening();
                  }
                }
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
            const mr = mime
              ? new MediaRecorder(stream, { mimeType: mime })
              : new MediaRecorder(stream);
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
  }

  private teardownCaptureNodes() {
    if (this.workletNode) {
      try {
        this.workletNode.port.onmessage = null;
        this.workletNode.disconnect();
      } catch {
        // Ignore
      }
      this.workletNode = null;
    }
    if (this.workletSource) {
      try {
        this.workletSource.disconnect();
      } catch {
        // Ignore
      }
      this.workletSource = null;
    }
    if (this.workletSilenceGain) {
      try {
        this.workletSilenceGain.disconnect();
      } catch {
        // Ignore
      }
      this.workletSilenceGain = null;
    }
  }

  /** Stop capturing audio, transcribe via local resident worker first, and invoke `onTranscript`. */
  async stopListening(): Promise<string> {
    if (this.phase !== "listening") return "";
    this.setPhase("processing");
    this.stopMeter();
    const stopAt = performance.now();

    const sr = this.recognition;
    this.recognition = null;
    if (sr) {
      await new Promise<void>((resolve) => {
        let done = false;
        const finish = () => {
          if (done) return;
          done = true;
          resolve();
        };
        const prevEnd = sr.onend;
        sr.onend = () => {
          prevEnd?.();
          finish();
        };
        window.setTimeout(finish, 260);
        try {
          sr.stop();
        } catch {
          finish();
        }
      });
    }

    this.teardownCaptureNodes();
    const pcmCaptured = this.pcmChunks;
    const firstSpeechIdx = this.firstSpeechChunkIdx;
    const lastSpeechIdx = this.lastSpeechChunkIdx;
    const wasWorklet = this.usedWorkletCapture;
    this.pcmChunks = [];
    this.firstSpeechChunkIdx = -1;
    this.lastSpeechChunkIdx = -1;
    this.usedWorkletCapture = false;

    let recordedBlob: Blob | null = null;
    let preTrimmed = false;
    if (pcmCaptured.length > 0 && this.audioCtx) {
      const trimmed = trimSpeechChunks(
        pcmCaptured,
        firstSpeechIdx,
        lastSpeechIdx,
        this.audioCtx.sampleRate,
      );
      preTrimmed = wasWorklet && trimmed.trimmed;
      recordedBlob = encodePcm16WavBlob(trimmed.chunks, this.audioCtx.sampleRate);
    }

    const mr = this.recorder;
    this.recorder = null;
    if (mr && mr.state !== "inactive") {
      const mrBlob = await new Promise<Blob>((resolve) => {
        mr.onstop = () => {
          resolve(new Blob(this.chunks, { type: mr.mimeType || "audio/webm" }));
        };
        try {
          mr.stop();
        } catch {
          resolve(new Blob(this.chunks, { type: "audio/webm" }));
        }
      });
      if (!recordedBlob) recordedBlob = mrBlob;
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

    let text = "";
    let usedCloud = false;
    const skipServerStt = Boolean(browserFallback && Date.now() < this.serverSttUnavailableUntil);
    if (!skipServerStt && recordedBlob && recordedBlob.size > 512) {
      try {
        const b64 = await blobToBase64(recordedBlob);
        const mime = recordedBlob.type || "audio/wav";
        const ext = mime.includes("wav") ? "wav" : mime.includes("ogg") ? "ogg" : "webm";
        const res = await api.computerVoiceTranscribe({
          audio_base64: b64,
          mime,
          filename: `voice.${ext}`,
          ground: true,
          pre_trimmed: preTrimmed,
        });
        usedCloud = Boolean(res.cloud_fallback);
        if (usedCloud) this.setCloudFallback(true);
        else if (res.text?.trim()) this.setCloudFallback(false);
        if (res.text?.trim()) {
          text = res.text.trim();
          this.serverSttUnavailableUntil = 0;
        } else if (res.fallback === "browser") {
          this.serverSttUnavailableUntil = Date.now() + 15_000;
        }
        const totalMs = Math.round(performance.now() - stopAt);
        if (text) {
          void api
            .recordVoiceLatency({
              ts_unix: Math.floor(Date.now() / 1000),
              device: "laptop",
              vad_ms: Number(res.vad_ms || 0),
              stt_ms: Number(res.stt_ms || totalMs),
              grounding_ms: Number(res.grounding_ms || 0),
              llm_first_sentence_ms: 0,
              tts_first_audio_ms: 0,
              total_ms: totalMs,
              stt_engine: res.engine ?? null,
              cloud_fallback: usedCloud,
            })
            .catch(() => {});
        }
      } catch (err) {
        if (!browserFallback) {
          this.callbacks.onError?.(err instanceof Error ? err.message : String(err));
        }
      }
    }

    if (!text && browserFallback) {
      text = browserFallback;
    }

    this.setPhase("idle");
    if (text) {
      this.callbacks.onTranscript?.(text, {
        viaPushToTalk: this.startedViaPushToTalk,
        cloudFallback: usedCloud,
      });
    } else if (this.continuousVad && !this.browserSrError) {
      // In hands-free mode, ignore brief ambient clicks/breaths and re-arm listening quietly.
      window.setTimeout(() => {
        if (this.continuousVad && this.phase === "idle") {
          void this.startListening({ autoVad: true });
        }
      }, 180);
    } else if (this.browserSrError) {
      const reason =
        this.browserSrError === "not-allowed"
          ? "Microphone permission was denied in the browser."
          : this.browserSrError === "network"
            ? "Browser speech recognition requires network access and local Whisper is not installed. Install local Whisper or configure an OpenAI/Groq key in Settings."
            : `Speech recognition error (${this.browserSrError}).`;
      this.callbacks.onError?.(reason);
    } else if (!this.heardSpeechInUtterance) {
      this.callbacks.onError?.("No speech detected — check your microphone input and try again.");
    } else {
      this.callbacks.onError?.(
        "Could not transcribe audio. Check microphone volume or local Whisper status in Settings.",
      );
    }
    return text;
  }

  async abortListening() {
    this.listenSeq += 1;
    this.continuousVad = false;
    this.stopMeter();
    this.teardownCaptureNodes();
    this.pcmChunks = [];
    this.firstSpeechChunkIdx = -1;
    this.lastSpeechChunkIdx = -1;
    this.usedWorkletCapture = false;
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
