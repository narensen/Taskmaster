/**
 * Tells a person's voice from a room. Sound is read in frames of 20 ms. A frame is speech when it is
 * clearly louder than the room has been lately, and an utterance only starts once some of those frames
 * also have the pitch of a voice. A fan, a key press or a breath has the one without the other.
 *
 * 50 frames/s × 1 open microphone. Each is a sort of 100 numbers and about 30,000 multiplications.
 */
const FRAME_MS = 20;
const ROOM_FRAMES = 100;
const RECENT = 10;
const PITCH_RATE = 8000;
const PITCH_WINDOW = 320;
/** From 70 to 400 Hz. */
const LAG_MIN = 20;
const LAG_MAX = 114;

const db = (x: number) => 20 * Math.log10(x + 1e-7);

export interface GateFrame {
  /** Loudness without rumble, from 0 to 1 as in the samples. */
  rms: number;
  loud: boolean;
  voiced: boolean;
}

export class SpeechGate {
  /** Sample numbers of the utterance: where it began and where its last speech ended. */
  start = -1;
  end = -1;
  samples = 0;
  level = 0;
  /** How loud the room is by itself, in dB. */
  floor = -62;

  private readonly size: number;
  private readonly step: number;
  private readonly hp: number;
  private frame: Float32Array;
  private filled = 0;
  private lastIn = 0;
  private lastOut = 0;
  private readonly room: number[] = [];
  private readonly recent: GateFrame[] = [];
  private readonly tail = new Float32Array(PITCH_WINDOW + LAG_MAX);

  readonly rate: number;
  private readonly onFrame?: (frame: GateFrame) => void;

  constructor(rate: number, onFrame?: (frame: GateFrame) => void) {
    this.rate = rate;
    this.onFrame = onFrame;
    this.size = Math.round((rate * FRAME_MS) / 1000);
    this.frame = new Float32Array(this.size);
    this.step = rate / PITCH_RATE;
    const rc = 1 / (2 * Math.PI * 110);
    this.hp = rc / (rc + 1 / rate);
  }

  get heard() { return this.start >= 0; }
  get speechMs() { return this.heard ? ((this.end - this.start) * 1000) / this.rate : 0; }
  /** Time since the last speech, in sound and not on the clock, so a busy page never cuts a sentence. */
  get silenceMs() { return this.heard ? ((this.samples - this.end) * 1000) / this.rate : 0; }

  push(chunk: Float32Array) {
    for (let i = 0; i < chunk.length; i++) {
      const x = chunk[i]!;
      // Takes out the hum of a desk, a fan or the mains.
      this.lastOut = this.hp * (this.lastOut + x - this.lastIn);
      this.lastIn = x;
      this.frame[this.filled++] = this.lastOut;
      this.samples++;
      if (this.filled === this.size) {
        this.filled = 0;
        this.read();
      }
    }
  }

  private read() {
    let sum = 0;
    for (let i = 0; i < this.size; i++) sum += this.frame[i]! * this.frame[i]!;
    const rms = Math.sqrt(sum / this.size);
    const loudness = db(rms);

    this.room.push(loudness);
    if (this.room.length > ROOM_FRAMES) this.room.shift();
    const sorted = [...this.room].sort((a, b) => a - b);
    // Between words even a fast speaker is quiet for a moment, so a low percentile is the room.
    const quiet = Math.max(-75, sorted[Math.floor(sorted.length * 0.15)]!);
    // Down at once, up slowly: a long word must not become the room.
    this.floor = quiet < this.floor ? quiet : Math.min(quiet, this.floor + (this.heard ? 0.12 : 0.5));

    const loud = loudness > Math.max(-56, this.floor + 8);
    const pitched = this.pitched();
    const frame: GateFrame = { rms, loud, voiced: pitched && loudness > Math.max(-56, this.floor + 4) };
    this.recent.push(frame);
    if (this.recent.length > RECENT) this.recent.shift();
    this.level = Math.min(1, Math.max(0, (loudness - this.floor - 4) / 34));

    if (!this.heard) {
      const n = this.recent.filter((f) => f.loud).length;
      const v = this.recent.filter((f) => f.voiced).length;
      if (n >= 5 && v >= 4) {
        const first = this.recent.findIndex((f) => f.loud);
        this.start = Math.max(0, this.samples - (this.recent.length - first) * this.size);
        this.end = this.samples;
      }
    } else if ((loud || frame.voiced) && this.recent.filter((f) => f.voiced).length >= 2) {
      // The end of a word may have no pitch, but it follows something that had. Typing does not.
      this.end = this.samples;
    }
    this.onFrame?.(frame);
  }

  /** Whether the last 40 ms repeat themselves the way a voice does. */
  private pitched(): boolean {
    const add = Math.floor(this.size / this.step);
    this.tail.copyWithin(0, add);
    const at = this.tail.length - add;
    for (let i = 0; i < add; i++) {
      const from = Math.floor(i * this.step);
      const to = Math.min(this.size, Math.max(from + 1, Math.floor((i + 1) * this.step)));
      let s = 0;
      for (let j = from; j < to; j++) s += this.frame[j]!;
      this.tail[at + i] = s / (to - from);
    }
    const base = LAG_MAX;
    let own = 0;
    for (let i = 0; i < PITCH_WINDOW; i++) own += this.tail[base + i]! ** 2;
    if (own < 1e-9) return false;
    for (let lag = LAG_MIN; lag <= LAG_MAX; lag++) {
      let cross = 0;
      let other = 0;
      for (let i = 0; i < PITCH_WINDOW; i++) {
        const b = this.tail[base + i - lag]!;
        cross += this.tail[base + i]! * b;
        other += b * b;
      }
      if (cross > 0 && cross * cross > 0.3 * own * other) return true;
    }
    return false;
  }
}

/**
 * Tells a person talking over the bot from the bot heard through the speakers. While the bot talks it
 * learns how loud the bot is in the microphone, and only a voice well above that counts.
 */
export class InterruptGate {
  private readonly gate: SpeechGate;
  private readonly hits: boolean[] = [];
  private frames = 0;
  private readonly fresh: boolean;
  private readonly playing: () => number;
  private readonly echo: { ratio: number };
  fired = false;

  /** `playing` is the loudness of what the speakers played in the last moment. `echo` is kept between replies. */
  constructor(rate: number, playing: () => number, echo: { ratio: number }) {
    this.playing = playing;
    this.echo = echo;
    this.fresh = echo.ratio === 0;
    this.gate = new SpeechGate(rate, (f) => this.read(f));
  }

  push(chunk: Float32Array): boolean {
    this.gate.push(chunk);
    return this.fired;
  }

  /** Ready to fire again, with what it learned. */
  rearm() {
    this.fired = false;
    this.hits.length = 0;
  }

  private read(f: GateFrame) {
    this.frames++;
    const out = this.playing();
    const ratio = out > 0.008 ? f.rms / out : 0;
    // The first half second of the first reply only listens to the room.
    const learning = this.fresh && this.frames <= 25;
    const over = !learning && f.voiced && f.rms > Math.max(0.016, this.echo.ratio * out * 2);
    // Learned fast at first and slowly later, or a person trying to cut in would be taken for echo.
    if (!over && ratio > 0) {
      const known = this.echo.ratio;
      this.echo.ratio = learning || ratio < known ? Math.max(known * 0.998, Math.min(ratio, 2)) : known + (Math.min(ratio, 2) - known) * 0.03;
    }
    this.hits.push(over);
    if (this.hits.length > 10) this.hits.shift();
    if (this.hits.filter(Boolean).length >= 6) this.fired = true;
  }
}

/** Joins the kept sound between two sample numbers and brings it to 16 kHz without folding high tones into the voice. */
export function cutTo16k(chunks: Float32Array[], first: number, from: number, to: number, rate: number): Float32Array {
  const total = chunks.reduce((n, c) => n + c.length, 0);
  const a = Math.max(0, Math.min(total, from - first));
  const b = Math.max(a, Math.min(total, to - first));
  const flat = new Float32Array(total);
  let at = 0;
  for (const c of chunks) { flat.set(c, at); at += c.length; }
  const src = flat.subarray(a, b);
  const ratio = rate / 16000;
  if (ratio <= 1.001) return src.slice();
  const half = Math.ceil(ratio * 6);
  const out = new Float32Array(Math.floor(src.length / ratio));
  for (let i = 0; i < out.length; i++) {
    const mid = i * ratio;
    const c = Math.round(mid);
    let sum = 0;
    let weight = 0;
    for (let k = -half; k <= half; k++) {
      const x = (c + k - mid) / ratio;
      const w = (Math.abs(x) < 1e-6 ? 1 : Math.sin(Math.PI * x) / (Math.PI * x)) * (0.5 + 0.5 * Math.cos((Math.PI * (c + k - mid)) / (half + 1)));
      weight += w;
      sum += w * (src[c + k] ?? 0);
    }
    out[i] = sum / weight;
  }
  return out;
}

export function wav16k(samples: Float32Array): Blob {
  const dv = new DataView(new ArrayBuffer(44 + samples.length * 2));
  const text = (pos: number, s: string) => { for (let i = 0; i < s.length; i++) dv.setUint8(pos + i, s.charCodeAt(i)); };
  text(0, "RIFF"); dv.setUint32(4, 36 + samples.length * 2, true); text(8, "WAVEfmt ");
  dv.setUint32(16, 16, true); dv.setUint16(20, 1, true); dv.setUint16(22, 1, true);
  dv.setUint32(24, 16000, true); dv.setUint32(28, 32000, true); dv.setUint16(32, 2, true); dv.setUint16(34, 16, true);
  text(36, "data"); dv.setUint32(40, samples.length * 2, true);
  for (let i = 0; i < samples.length; i++) dv.setInt16(44 + i * 2, Math.round(Math.max(-1, Math.min(1, samples[i]!)) * 32767), true);
  return new Blob([dv.buffer as ArrayBuffer], { type: "audio/wav" });
}
