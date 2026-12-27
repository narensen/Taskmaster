import { SpeechGate, cutTo16k, wav16k } from "../src/voiceGate";
import micUrl from "./mic.worklet.js?url&no-inline";

const BEFORE_MS = 320;
const AFTER_MS = 300;
const PAUSE_MS = 900;
const LONGEST_S = 30;
const QUIET_KEEP_S = 4;
/** With nobody speaking, the microphone closes after this. */
const GIVE_UP_S = 25;

export interface Ears {
  /** Whether somebody has begun to speak. */
  heard(): boolean;
  /** The utterance as a 16 kHz WAV, or null when nobody spoke or it was cancelled. */
  done: Promise<Blob | null>;
  /** Ends now and keeps what was said. */
  finish(): void;
  cancel(): void;
}

/** Opens the microphone for one utterance. It ends by itself after a pause. Throws when there is no microphone.
 * About 47 pieces of sound a second while it is open. */
export async function openEars(ctx: AudioContext, onLevel: (level: number) => void): Promise<Ears> {
  if (!navigator.mediaDevices?.getUserMedia || !ctx.audioWorklet) throw new Error("No microphone here.");
  const stream = await navigator.mediaDevices.getUserMedia({
    audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true },
  });
  const release = () => stream.getTracks().forEach((t) => t.stop());
  try {
    if (!ready.has(ctx)) await ctx.audioWorklet.addModule(micUrl);
    ready.add(ctx);
  } catch (err) {
    release();
    throw err;
  }
  const gate = new SpeechGate(ctx.sampleRate);
  const source = ctx.createMediaStreamSource(stream);
  const node = new AudioWorkletNode(ctx, "tm-phone-mic");
  const mute = ctx.createGain();
  mute.gain.value = 0;
  let pcm: Float32Array[] = [];
  let first = 0;
  let settle: (blob: Blob | null) => void = () => {};
  const done = new Promise<Blob | null>((resolve) => (settle = resolve));
  let open = true;
  const close = (keep: boolean) => {
    if (!open) return;
    open = false;
    node.port.onmessage = null;
    source.disconnect();
    node.disconnect();
    mute.disconnect();
    release();
    onLevel(0);
    const ms = gate.rate / 1000;
    const said = keep && gate.heard;
    settle(said ? wav16k(cutTo16k(pcm, first, Math.round(gate.start - BEFORE_MS * ms), Math.round(gate.end + AFTER_MS * ms), gate.rate)) : null);
    pcm = [];
  };
  node.port.onmessage = (e: MessageEvent<Float32Array>) => {
    pcm.push(e.data);
    gate.push(e.data);
    onLevel(gate.level);
    if (gate.heard) {
      if (gate.silenceMs >= PAUSE_MS || gate.samples - gate.start > LONGEST_S * gate.rate) close(true);
      return;
    }
    while (gate.samples - first > QUIET_KEEP_S * gate.rate && pcm.length > 1) first += pcm.shift()!.length;
    if (gate.samples > GIVE_UP_S * gate.rate) close(false);
  };
  source.connect(node).connect(mute).connect(ctx.destination);
  return { heard: () => gate.heard, done, finish: () => close(true), cancel: () => close(false) };
}
const ready = new WeakSet<AudioContext>();

export async function base64Of(blob: Blob): Promise<string> {
  const bytes = new Uint8Array(await blob.arrayBuffer());
  let text = "";
  for (let i = 0; i < bytes.length; i += 0x8000) text += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(text);
}
