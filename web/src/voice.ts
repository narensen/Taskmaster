import { api } from "./api";
import { toast } from "./overlay";
import { InterruptGate, SpeechGate, cutTo16k, wav16k } from "./voiceGate";
import { speakable, speechPieces } from "./voiceRouting";
import { personIn, withoutOwnWords } from "./voiceWords";

/** Which engine listens on this computer, asked once. */
let engineHere: Promise<string | null> | null = null;
let localVoicePrompted = false;
let localVoiceInstalling = false;

async function runLocalVoiceInstall(): Promise<void> {
  if (localVoiceInstalling) return;
  localVoiceInstalling = true;
  try {
    const initial = await api.installLocalVoice();
    toast(
      "Installing local voice…",
      initial.message || "Setting up speech recognition and a voice on this computer.",
      12_000,
    );
    const deadline = Date.now() + 20 * 60_000;
    while (Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 3000));
      const st = await api.voiceStatus().catch(() => null);
      const state = st?.install?.state;
      if (state === "ready") {
        toast("Local voice installed", st?.install?.message || "Speech now works on this computer.", 8000);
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
  const asked = api.voiceStatus();
  engineHere = asked.then((st) => (st.ready ? st.stt_engine ?? st.engine ?? null : null)).catch(() => null);
  try {
    const st = await asked;
    if (st.ready || st.cloud_fallback_configured || st.install?.state === "installing" || st.install?.state === "ready") {
      return;
    }
    toast(
      "Install local voice?",
      "Bots can listen and speak without the internet. It is about 1 GB to download.",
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

/** Hands over 1024 samples at a time, about 47 messages a second. */
const WORKLET_PROCESSOR_SRC = `
class TmPcmCaptureProcessor extends AudioWorkletProcessor {
  constructor() { super(); this.kept = new Float32Array(1024); this.n = 0; }
  process(inputs) {
    const ch = inputs[0]?.[0];
    if (!ch) return true;
    for (let i = 0; i < ch.length; i++) {
      this.kept[this.n++] = ch[i];
      if (this.n === this.kept.length) {
        this.port.postMessage(this.kept, [this.kept.buffer]);
        this.kept = new Float32Array(1024);
        this.n = 0;
      }
    }
    return true;
  }
}
registerProcessor('tm-pcm16-capture', TmPcmCaptureProcessor);
`;

/** Kept from before the first word and after the last one, so neither is clipped. */
const BEFORE_MS = 320;
const AFTER_MS = 380;
/** A pause this long is read ahead: if nothing more is said, the words are already there. */
const READ_AHEAD_MS = 420;
const READ_AHEAD_FAST_MS = 260;
/** Speech is also read while it goes on, when that takes the engine less than this. */
const FAST_EARS_MS = 260;
const LIVE_EVERY_MS = 450;
const LIVE_LONGEST_S = 28;
/** Sound kept while nobody has spoken yet. */
const QUIET_KEEP_S = 8;
/** While the bot talks, the last seconds of the microphone are read this often for words that are not its own. */
const CUT_IN_EVERY_MS = 300;
const CUT_IN_KEEP_S = 2.6;
/** The bot speaks softly for this long when someone may be cutting in. */
const DUCK_MS = 900;
const DUCK_TO = 0.22;
const LONGEST_S = 90;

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

async function blobToBase64(blob: Blob): Promise<string> {
  const bytes = new Uint8Array(await blob.arrayBuffer());
  const parts: string[] = [];
  const step = 0x8000;
  for (let i = 0; i < bytes.length; i += step) {
    parts.push(String.fromCharCode(...bytes.subarray(i, i + step)));
  }
  return btoa(parts.join(""));
}

interface Heard {
  text: string;
  cloud: boolean;
  fallback: boolean;
  engine: string | null;
  vad: number;
  stt: number;
  grounding: number;
}

const plain = (s: string) => s.toLowerCase().replace(/[^\p{L}\p{N} ]+/gu, " ").replace(/\s+/g, " ").trim();

/** Whether `text` is a scrap of what the bot itself just said, picked up from the speakers. */
export function isOwnEcho(text: string, said: string): boolean {
  const heard = plain(text);
  return heard.length > 0 && heard.split(" ").length <= 12 && ` ${plain(said)} `.includes(` ${heard} `);
}

/**
 * Full-duplex Web AudioWorklet + Server/Local STT & streaming sentence Kokoro TTS controller.
 * - Captures 16 kHz mono WAV via `AudioWorkletNode` (zero ffmpeg transcode on local speech worker),
 *   falling back to `MediaRecorder` when AudioWorklet is unavailable.
 * - `voiceGate.ts` tells a voice from the room, and the person from the bot heard through the speakers.
 * - A pause is transcribed while it lasts. What was said decides how long to wait for more.
 */
export class VoiceController {
  private phase: VoicePhase = "idle";
  private callbacks: VoiceCallbacks;
  private audioCtx: AudioContext | null = null;
  private workletLoaded = false;
  private workletLoadPromise: Promise<boolean> | null = null;
  private levelRaf: number | null = null;
  private activeSource: AudioBufferSourceNode | null = null;
  private activeAnalyser: AnalyserNode | null = null;
  private activeSourceResolve: (() => void) | null = null;
  private ttsAbort: AbortController | null = null;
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
  /** How loud the bot is in the microphone. Learned while it talks, and kept for this conversation. */
  private readonly echo = { ratio: 0 };
  private playing: { loud: Float32Array; from: number } | null = null;
  private lastSaid = "";
  /** The piece being spoken and the one before it: all that can still ring in the room. */
  private sayingNow = "";
  private volume: GainNode | null = null;
  private duckedUntil = 0;
  /** A conversation keeps one microphone open, so nothing is missed between two turns. */
  private conversation = false;
  private heldMic: MediaStream | null = null;
  private saidUntil = 0;
  private bargeInWorkletNode: AudioWorkletNode | null = null;
  private bargeInWorkletSource: MediaStreamAudioSourceNode | null = null;
  private bargeInMuteGain: GainNode | null = null;

  private micStream: MediaStream | null = null;
  /** Reused per (micCtx, stream) so WebKitGTK/GStreamer does not leak capture pipelines across listen/barge-in cycles. */
  private micSourceCtx: AudioContext | null = null;
  private micSourceStream: MediaStream | null = null;
  private micSourceNode: MediaStreamAudioSourceNode | null = null;
  private workletNode: AudioWorkletNode | null = null;
  private workletSource: MediaStreamAudioSourceNode | null = null;
  private workletSilenceGain: GainNode | null = null;
  /** Only for the microphone, so a busy recorder can never make the bot's voice crackle. */
  private micCtx: AudioContext | null = null;
  private gate: SpeechGate | null = null;
  private pcm: Float32Array[] = [];
  /** The sample number at which `pcm` begins. */
  private pcmFirst = 0;
  private ahead: { end: number; words: Promise<Heard | null>; text: string | null } | null = null;
  private localEars = false;
  /** How long the engine took for the last piece, there and back. */
  private earsMs = Infinity;
  private live: { busy: boolean; at: number } = { busy: false, at: 0 };
  private seeded = false;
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

  /** From the first word to the end of its reading. A bot with something to say waits for it. */
  get hearing(): boolean {
    return this.phase === "processing" || (this.phase === "listening" && (this.gate ? this.gate.heard : this.seeded));
  }

  /** From here to `dispose` this is a conversation: the microphone stays open, also while the bot talks. */
  converse() {
    this.conversation = true;
  }

  private async takeMic(): Promise<MediaStream> {
    const held = this.heldMic;
    this.heldMic = null;
    if (held?.getAudioTracks().some((t) => t.readyState === "live")) return held;
    return navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true } });
  }

  private clearMicSource(onlyFor?: MediaStream | null) {
    if (onlyFor && this.micSourceStream !== onlyFor) return;
    if (this.micSourceNode) {
      try {
        this.micSourceNode.disconnect();
      } catch {
        // Ignore
      }
      this.micSourceNode = null;
    }
    this.micSourceCtx = null;
    this.micSourceStream = null;
  }

  private getMicSource(ctx: AudioContext, stream: MediaStream): MediaStreamAudioSourceNode {
    if (this.micSourceNode && this.micSourceStream === stream && this.micSourceCtx === ctx) {
      return this.micSourceNode;
    }
    this.clearMicSource();
    const src = ctx.createMediaStreamSource(stream);
    this.micSourceCtx = ctx;
    this.micSourceStream = stream;
    this.micSourceNode = src;
    return src;
  }

  private letGo(stream: MediaStream | null) {
    if (!stream) return;
    if (this.conversation && !this.heldMic) this.heldMic = stream;
    else if (stream !== this.heldMic) {
      this.clearMicSource(stream);
      stream.getTracks().forEach((t) => t.stop());
    }
  }

  private duck() {
    this.duckedUntil = performance.now() + DUCK_MS;
    const { volume, audioCtx } = this;
    if (!volume || !audioCtx) return;
    volume.gain.cancelScheduledValues(audioCtx.currentTime);
    volume.gain.setTargetAtTime(DUCK_TO, audioCtx.currentTime, 0.02);
    volume.gain.setTargetAtTime(1, audioCtx.currentTime + DUCK_MS / 1000, 0.08);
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

  private ensureAudioContext(kind: "play" | "mic" = "play"): AudioContext | null {
    if (typeof window === "undefined") return null;
    const Ctor =
      window.AudioContext ||
      (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!Ctor) return null;
    let ctx = kind === "mic" ? this.micCtx : this.audioCtx;
    if (!ctx || ctx.state === "closed") {
      ctx = new Ctor(kind === "play" ? { latencyHint: "playback" } : undefined);
      if (kind === "mic") {
        this.clearMicSource();
        this.micCtx = ctx;
        this.workletLoaded = false;
        this.workletLoadPromise = null;
      } else {
        this.audioCtx = ctx;
      }
    }
    if (ctx.state === "suspended") {
      void ctx.resume().catch(() => {});
    }
    return ctx;
  }

  /** The loudest moment the speakers played in the last 0.4 s, which is as long as a room rings. */
  private playingNow = (): number => {
    const { playing, audioCtx } = this;
    if (!playing || !audioCtx) return this.activeAudioEl ? 0.12 : 0;
    const at = Math.floor((audioCtx.currentTime - playing.from) * 50);
    let most = 0;
    for (let i = Math.max(0, at - 20); i <= Math.min(at + 1, playing.loud.length - 1); i++) most = Math.max(most, playing.loud[i]!);
    return performance.now() < this.duckedUntil ? most * 0.6 : most;
  };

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
    this.letGo(this.bargeInStream);
    this.bargeInStream = null;
  }

  /** Monitor mic during playback so speaking stops TTS within ~300ms and hands off the live mic stream cleanly. */
  private async startBargeInMonitor(seq: number) {
    this.stopBargeInMonitor();
    if (!(this.continuousVad || this.conversation) || !navigator.mediaDevices?.getUserMedia) return;
    try {
      const stream = await this.takeMic();
      if (seq !== this.playbackSeq || this.phase !== "speaking") return this.letGo(stream);
      const ctx = this.ensureAudioContext("mic");
      if (!ctx) return this.letGo(stream);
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
      const interrupt = new InterruptGate(ctx.sampleRate, this.playingNow, this.echo);

      if (await this.ensureWorkletModule(ctx)) {
        if (seq !== this.playbackSeq || this.phase !== "speaking" || this.bargeInStream !== stream) {
          return;
        }
        const src = this.getMicSource(ctx, stream);
        const node = new AudioWorkletNode(ctx, "tm-pcm16-capture");
        const mute = ctx.createGain();
        mute.gain.value = 0;
        let interruptFired = false;
        const speech = new SpeechGate(ctx.sampleRate, (frame) => {
          if (interrupt.pushFrame(frame)) interruptFired = true;
        });
        let reading = false;
        let readAt = 0;
        let readTo = 0;
        let doubt = 0;
        const readWords = () => {
          reading = true;
          readAt = performance.now();
          readTo = speech.end;
          const kept = this.bargeInPreRoll;
          const total = kept.reduce((n, c) => n + c.length, 0);
          void this.transcribe(wav16k(cutTo16k(kept, 0, 0, total, ctx.sampleRate)), false).then((h) => {
            reading = false;
            if (seq !== this.playbackSeq || this.phase !== "speaking") return;
            const who = personIn(h?.text ?? "", this.sayingNow);
            doubt = who ? doubt + who : Math.max(0, doubt - 1);
            if (doubt >= 2) triggerBargeIn();
            else if (who) this.duck();
          });
        };
        // 47 pieces of sound a second. One shared SpeechGate feeds both interrupt detection and word readback.
        node.port.onmessage = (ev: MessageEvent<Float32Array>) => {
          if (seq !== this.playbackSeq || this.phase !== "speaking") return;
          const samples = ev.data;
          if (!samples || samples.length === 0) return;
          const byWords = this.localEars && this.earsMs < FAST_EARS_MS;
          this.bargeInPreRoll.push(samples);
          if (this.bargeInPreRoll.length * samples.length > ctx.sampleRate * (byWords ? CUT_IN_KEEP_S : 0.7)) this.bargeInPreRoll.shift();
          interruptFired = false;
          speech.push(samples);
          const loud = interruptFired || interrupt.fired;
          if (!byWords) {
            if (loud) triggerBargeIn();
            return;
          }
          if (loud) {
            // Clearly louder than the bot. It makes room at once, and the words decide.
            interrupt.rearm();
            this.duck();
            readAt = 0;
          }
          if (!reading && speech.heard && speech.end > readTo && performance.now() - readAt > CUT_IN_EVERY_MS) readWords();
        };
        src.connect(node);
        node.connect(mute);
        mute.connect(ctx.destination);
        this.bargeInWorkletSource = src;
        this.bargeInWorkletNode = node;
        this.bargeInMuteGain = mute;
        return;
      }

      const src = this.getMicSource(ctx, stream);
      const analyser = ctx.createAnalyser();
      analyser.fftSize = 256;
      src.connect(analyser);
      this.bargeInWorkletSource = src;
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
    if (this.ttsAbort) {
      this.ttsAbort.abort();
      this.ttsAbort = null;
    }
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
    if (this.activeAnalyser) {
      try {
        this.activeAnalyser.disconnect();
      } catch {
        // Ignore
      }
      this.activeAnalyser = null;
    }
    if (this.volume) {
      try {
        this.volume.disconnect();
      } catch {
        // Ignore
      }
      this.volume = null;
    }
    if (this.playing) this.saidUntil = performance.now();
    this.playing = null;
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
      if (document.hidden) return;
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
    const clean = speakable(text);
    if (!clean) return;

    this.stopSpeaking();
    if (this.phase === "listening") void this.abortListening();
    const seq = this.playbackSeq;
    this.lastSaid = clean;
    this.sayingNow = clean;
    this.setPhase("speaking");
    if (opts?.bargeInMonitor ?? this.continuousVad) {
      void this.startBargeInMonitor(seq);
    }

    const sentences = speechPieces(clean);
    const speakStarted = performance.now();
    let firstAudioMs = 0;
    let lastTtsEngine: string | null = null;
    let usedCloud = false;
    let remainingSpeech = clean;

    const abort = new AbortController();
    this.ttsAbort = abort;
    const { signal } = abort;
    const fetchChunk = (clause: string) => {
      if (signal.aborted) return Promise.reject(new DOMException("Aborted", "AbortError"));
      const req = api.computerVoiceSpeakMeta({
        text: clause,
        voice: opts?.voice,
        bot_id: opts?.botId,
      });
      return new Promise<Awaited<typeof req>>((resolve, reject) => {
        const onAbort = () => reject(new DOMException("Aborted", "AbortError"));
        signal.addEventListener("abort", onAbort, { once: true });
        req.then(
          (value) => {
            signal.removeEventListener("abort", onAbort);
            resolve(value);
          },
          (err) => {
            signal.removeEventListener("abort", onAbort);
            reject(err);
          },
        );
      });
    };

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
              const volume = ctx.createGain();
              src.connect(analyser);
              analyser.connect(volume);
              volume.connect(ctx.destination);
              this.volume = volume;
              this.activeAnalyser = analyser;
              this.activeSource = src;
              this.sayingNow = sentences.slice(Math.max(0, i - 1), i + 1).join(" ");
              const wave = buf.getChannelData(0);
              const step = Math.round(buf.sampleRate / 50);
              const loud = new Float32Array(Math.ceil(wave.length / step));
              for (let k = 0; k < loud.length; k++) {
                let sum = 0;
                const end = Math.min(wave.length, (k + 1) * step);
                for (let q = k * step; q < end; q++) sum += wave[q]! * wave[q]!;
                loud[k] = Math.sqrt(sum / Math.max(1, end - k * step));
              }
              this.startAnalyserMeter(analyser);
              await new Promise<void>((resolve) => {
                this.activeSourceResolve = resolve;
                src.onended = () => {
                  try { src.disconnect(); } catch { /* ignore */ }
                  try { analyser.disconnect(); } catch { /* ignore */ }
                  try { volume.disconnect(); } catch { /* ignore */ }
                  if (this.activeAnalyser === analyser) this.activeAnalyser = null;
                  if (this.volume === volume) this.volume = null;
                  if (this.activeSourceResolve === resolve) this.activeSourceResolve = null;
                  resolve();
                };
                this.playing = { loud, from: ctx.currentTime };
                src.start(0);
              });
              if (this.activeSource === src) {
                this.activeSource = null;
                this.saidUntil = performance.now();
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
      if (signal.aborted || seq !== this.playbackSeq) return;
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
          if (document.hidden) return;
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
    void engineHere?.then((engine) => {
      if (!engine || this.localEars) return;
      this.localEars = true;
      // Known to be quick, so the very first sentence already shows its words.
      if (engine === "cohere-transcribe") this.earsMs = Math.min(this.earsMs, 120);
    });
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
    this.seeded = Boolean(opts?.seedPcmChunks?.length);
    this.heardSpeechInUtterance = this.seeded;
    this.speechStartedAt = this.seeded ? performance.now() : 0;
    this.silenceSince = 0;
    this.browserFinalText = "";
    this.browserInterimText = "";
    this.browserSrError = null;
    this.pcm = [];
    this.pcmFirst = 0;
    this.gate = null;
    this.ahead = null;
    this.live = { busy: false, at: 0 };

    const win = window as unknown as {
      SpeechRecognition?: new () => SpeechRecognitionLike;
      webkitSpeechRecognition?: new () => SpeechRecognitionLike;
    };
    const SR = win.SpeechRecognition || win.webkitSpeechRecognition;

    let stream: MediaStream | null = opts?.reuseStream ?? null;
    try {
      if (!stream && navigator.mediaDevices) {
        stream = await this.takeMic();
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

    if (seq !== this.listenSeq) return this.letGo(stream);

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
            if (!this.live.at) this.callbacks.onInterim?.(combined);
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
      const ctx = this.ensureAudioContext("mic");
      let attachedWorklet = false;
      if (ctx && (await this.ensureWorkletModule(ctx))) {
        try {
          if (this.phase === "listening" && this.micStream === stream) {
            const src = this.getMicSource(ctx, stream);
            const node = new AudioWorkletNode(ctx, "tm-pcm16-capture");
            const mute = ctx.createGain();
            mute.gain.value = 0;
            const gate = new SpeechGate(ctx.sampleRate);
            this.gate = gate;
            for (const chunk of opts?.seedPcmChunks ?? []) this.keep(gate, chunk);
            node.port.onmessage = (ev: MessageEvent<Float32Array>) => {
              if (!ev.data?.length || this.gate !== gate) return;
              this.keep(gate, ev.data);
              this.emitLevel(gate.level);
              if (this.phase === "listening" && (this.continuousVad || this.autoStopOnSilence)) this.maybeEnd(gate);
            };
            src.connect(node);
            node.connect(mute);
            mute.connect(ctx.destination);
            this.workletSource = src;
            this.workletNode = node;
            this.workletSilenceGain = mute;
            attachedWorklet = true;
          }
        } catch {
          attachedWorklet = false;
        }
      }

      if (!attachedWorklet) {
        if (ctx) {
          const src = this.getMicSource(ctx, stream);
          const analyser = ctx.createAnalyser();
          analyser.fftSize = 256;
          src.connect(analyser);
          this.workletSource = src;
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

  private keep(gate: SpeechGate, chunk: Float32Array) {
    this.pcm.push(chunk);
    gate.push(chunk);
    if (gate.heard) this.heardSpeechInUtterance = true;
    while (!gate.heard && gate.samples - this.pcmFirst > QUIET_KEEP_S * gate.rate && this.pcm.length > 1) {
      this.pcmFirst += this.pcm.shift()!.length;
    }
  }

  /** Runs for each 21 ms of sound while the microphone is open. */
  private maybeEnd(gate: SpeechGate) {
    if (!gate.heard) return;
    const quiet = gate.silenceMs;
    if (gate.samples - gate.start > LONGEST_S * gate.rate) return void this.stopListening();
    const fast = this.localEars && this.earsMs < FAST_EARS_MS;
    // Reading ahead is for the speech engine on this computer. A paid one is asked once, at the end.
    if (this.localEars && quiet >= (fast ? READ_AHEAD_FAST_MS : READ_AHEAD_MS) && this.ahead?.end !== gate.end) {
      const ahead: NonNullable<VoiceController["ahead"]> = { end: gate.end, words: this.transcribe(this.cut(gate)), text: null };
      this.ahead = ahead;
      void ahead.words.then((h) => {
        ahead.text = h?.text ?? "";
        if (ahead.text && this.ahead === ahead) this.showWords(ahead.text);
      });
    } else if (fast && quiet < READ_AHEAD_FAST_MS) this.readLive(gate);
    const read = this.ahead?.end === gate.end ? this.ahead.text : null;
    const said = read ?? [this.browserFinalText, this.browserInterimText].filter(Boolean).join(" ");
    let wait = computeSmartEndpointMs(this.vadEndpointMs, said);
    // A whole sentence needs no long silence after it.
    if (read && wait === this.vadEndpointMs && /[.?!]$/.test(read) && read.split(" ").length >= 3) wait = Math.min(wait, fast ? 720 : 850);
    if (quiet >= wait) void this.stopListening();
  }

  /** The words so far, on screen while they are being said. About two a second, one at a time, each of at most 28 s. */
  private readLive(gate: SpeechGate) {
    const { live } = this;
    const now = performance.now();
    if (live.busy || gate.speechMs < 350 || gate.speechMs > LIVE_LONGEST_S * 1000 || now - live.at < Math.max(LIVE_EVERY_MS, this.earsMs * 4)) return;
    live.busy = true;
    live.at = now;
    void this.transcribe(this.cut(gate), false).then((h) => {
      live.busy = false;
      if (h?.text && this.gate === gate && this.phase === "listening" && this.ahead?.end !== gate.end) this.showWords(h.text);
    });
  }

  private showWords(text: string) {
    const words = this.seeded ? withoutOwnWords(text, this.lastSaid) : text;
    if (words) this.callbacks.onInterim?.(words);
  }

  private cut(gate: SpeechGate): Blob {
    const ms = gate.rate / 1000;
    const from = gate.heard ? gate.start - BEFORE_MS * ms : this.pcmFirst;
    const to = gate.heard ? gate.end + AFTER_MS * ms : gate.samples;
    return wav16k(cutTo16k(this.pcm, this.pcmFirst, Math.round(from), Math.round(to), gate.rate));
  }

  private async transcribe(blob: Blob, final = true): Promise<Heard | null> {
    const asked = performance.now();
    const mime = blob.type || "audio/wav";
    const ext = mime.includes("wav") ? "wav" : mime.includes("ogg") ? "ogg" : "webm";
    const res = await api.computerVoiceTranscribe({
      audio_base64: await blobToBase64(blob),
      mime,
      filename: `voice.${ext}`,
      ground: final,
      pre_trimmed: false,
    }).catch((err: unknown) => {
      this.transcribeError = err instanceof Error ? err.message : String(err);
      return null;
    });
    if (!res) return null;
    if (res.text) {
      this.localEars = !res.cloud_fallback;
      this.earsMs = performance.now() - asked;
    }
    return {
      text: res.text?.trim() ?? "",
      cloud: Boolean(res.cloud_fallback),
      fallback: res.fallback === "browser",
      engine: res.engine ?? null,
      vad: Number(res.vad_ms || 0),
      stt: Number(res.stt_ms || 0),
      grounding: Number(res.grounding_ms || 0),
    };
  }
  private transcribeError = "";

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
    const gate = this.gate;
    const ahead = this.ahead;
    let recordedBlob: Blob | null = null;
    // Nothing was said: a tap on the button still sends the last seconds, in case the voice was very soft.
    if (gate && this.pcm.length > 0) recordedBlob = this.cut(gate);
    this.gate = null;
    this.ahead = null;
    this.pcm = [];
    this.pcmFirst = 0;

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

    this.letGo(this.micStream);
    this.micStream = null;

    const browserFallback = [this.browserFinalText, this.browserInterimText]
      .filter(Boolean)
      .join(" ")
      .trim();

    let text = "";
    let usedCloud = false;
    let failed = false;
    const startedAt = stopAt - (gate ? ((gate.samples - Math.max(0, gate.start)) * 1000) / gate.rate : 0);
    const skipServerStt = Boolean(browserFallback && Date.now() < this.serverSttUnavailableUntil);
    if (!skipServerStt && recordedBlob && recordedBlob.size > 512) {
      this.transcribeError = "";
      const heard = (gate && ahead?.end === gate.end ? await ahead.words : null) ?? await this.transcribe(recordedBlob);
      if (heard) {
        usedCloud = heard.cloud;
        if (usedCloud) this.setCloudFallback(true);
        else if (heard.text) this.setCloudFallback(false);
        if (heard.text) {
          text = heard.text;
          this.serverSttUnavailableUntil = 0;
        } else if (heard.fallback) {
          this.serverSttUnavailableUntil = Date.now() + 15_000;
        }
        const totalMs = Math.round(performance.now() - stopAt);
        if (text) {
          void api
            .recordVoiceLatency({
              ts_unix: Math.floor(Date.now() / 1000),
              device: "laptop",
              vad_ms: heard.vad,
              stt_ms: heard.stt || totalMs,
              grounding_ms: heard.grounding,
              llm_first_sentence_ms: 0,
              tts_first_audio_ms: 0,
              total_ms: totalMs,
              stt_engine: heard.engine,
              cloud_fallback: usedCloud,
            })
            .catch(() => {});
        }
      } else if (this.transcribeError && !browserFallback) {
        failed = true;
        this.callbacks.onError?.(this.transcribeError);
      }
    }
    // The bot answers people, not itself.
    const justSpoke = this.seeded || startedAt - this.saidUntil < 1500;
    if (text && gate && this.continuousVad && justSpoke) text = isOwnEcho(text, this.lastSaid) ? "" : this.seeded ? withoutOwnWords(text, this.lastSaid) : text;

    if (!text && browserFallback) {
      text = browserFallback;
    }

    this.setPhase("idle");
    if (text) {
      this.callbacks.onTranscript?.(text, {
        viaPushToTalk: this.startedViaPushToTalk,
        cloudFallback: usedCloud,
      });
    } else if (failed) {
      // Said already.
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
            ? "Browser speech recognition requires network access and offline voice is not installed. Install it in Settings → Voice."
            : `Speech recognition error (${this.browserSrError}).`;
      this.callbacks.onError?.(reason);
    } else if (!this.heardSpeechInUtterance) {
      this.callbacks.onError?.("No speech detected — check your microphone input and try again.");
    } else {
      this.callbacks.onError?.(
        "Could not transcribe audio. Check the microphone volume, or offline voice in Settings → Voice.",
      );
    }
    return text;
  }

  async abortListening() {
    this.listenSeq += 1;
    this.continuousVad = false;
    this.stopMeter();
    this.teardownCaptureNodes();
    this.gate = null;
    this.ahead = null;
    this.pcm = [];
    this.pcmFirst = 0;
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
    this.letGo(this.micStream);
    this.micStream = null;
    if (this.phase === "listening" || this.phase === "processing") {
      this.setPhase("idle");
    }
  }

  dispose() {
    this.conversation = false;
    this.stopSpeaking();
    void this.abortListening();
    this.clearMicSource();
    this.heldMic?.getTracks().forEach((t) => t.stop());
    this.heldMic = null;
    if (this.audioCtx && this.audioCtx.state !== "closed") {
      void this.audioCtx.close().catch(() => {});
      this.audioCtx = null;
    }
    if (this.micCtx && this.micCtx.state !== "closed") {
      void this.micCtx.close().catch(() => {});
      this.micCtx = null;
    }
  }
}
