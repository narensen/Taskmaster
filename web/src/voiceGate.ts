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
  private readonly room = new Float64Array(ROOM_FRAMES);
  private readonly roomSorted = new Float64Array(ROOM_FRAMES);
  private roomLen = 0;
  private roomHead = 0;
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

    if (this.roomLen === ROOM_FRAMES) {
      const evicted = this.room[this.roomHead]!;
      let lo = 0;
      let hi = this.roomLen - 1;
      while (lo < hi) {
        const mid = (lo + hi) >>> 1;
        if (this.roomSorted[mid]! < evicted) lo = mid + 1;
        else hi = mid;
      }
      this.roomSorted.copyWithin(lo, lo + 1, this.roomLen);
      this.roomLen--;
    }
    this.room[this.roomHead] = loudness;
    this.roomHead = (this.roomHead + 1) % ROOM_FRAMES;
    let lo = 0;
    let hi = this.roomLen;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (this.roomSorted[mid]! < loudness) lo = mid + 1;
      else hi = mid;
    }
    if (lo < this.roomLen) this.roomSorted.copyWithin(lo + 1, lo, this.roomLen);
    this.roomSorted[lo] = loudness;
    this.roomLen++;

    // Between words even a fast speaker is quiet for a moment, so a low percentile is the room.
    const quiet = Math.max(-75, this.roomSorted[Math.floor(this.roomLen * 0.15)]!);
    // Down at once, up slowly: a long word must not become the room.
    this.floor = quiet < this.floor ? quiet : Math.min(quiet, this.floor + (this.heard ? 0.12 : 0.5));

    const loud = loudness > Math.max(-56, this.floor + 8);
    this.pushTail();
    const aboveFloor = loudness > Math.max(-56, this.floor + 4);
    const voiced = aboveFloor && this.pitched();
    const frame: GateFrame = { rms, loud, voiced };
    this.recent.push(frame);
    if (this.recent.length > RECENT) this.recent.shift();
    this.level = Math.min(1, Math.max(0, (loudness - this.floor - 4) / 34));

    if (!this.heard) {
      let n = 0;
      let v = 0;
      let first = -1;
      for (let i = 0; i < this.recent.length; i++) {
        const f = this.recent[i]!;
        if (f.loud) {
          n++;
          if (first < 0) first = i;
        }
        if (f.voiced) v++;
      }
      if (n >= 5 && v >= 4) {
        this.start = Math.max(0, this.samples - (this.recent.length - first) * this.size);
        this.end = this.samples;
      }
    } else if (loud || frame.voiced) {
      let v = 0;
      for (let i = 0; i < this.recent.length; i++) {
        if (this.recent[i]!.voiced) v++;
      }
      // The end of a word may have no pitch, but it follows something that had. Typing does not.
      if (v >= 2) this.end = this.samples;
    }
    this.onFrame?.(frame);
  }

  /** Appends the current frame (downsampled to 8 kHz) to the rolling 40 ms pitch window. */
  private pushTail() {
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
  }

  /** Whether the last 40 ms repeat themselves the way a voice does. */
  private pitched(): boolean {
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
  private gate: SpeechGate | null = null;
  private readonly rate: number;
  private readonly hits: boolean[] = [];
  private frames = 0;
  private readonly fresh: boolean;
  private readonly playing: () => number;
  private readonly echo: { ratio: number };
  fired = false;

  /** `playing` is the loudness of what the speakers played in the last moment. `echo` is kept between replies. */
  constructor(rate: number, playing: () => number, echo: { ratio: number }) {
    this.rate = rate;
    this.playing = playing;
    this.echo = echo;
    this.fresh = echo.ratio === 0;
  }

  push(chunk: Float32Array): boolean {
    this.gate ??= new SpeechGate(this.rate, (f) => this.read(f));
    this.gate.push(chunk);
    return this.fired;
  }

  /** Feeds a frame already computed by a shared SpeechGate, avoiding duplicate VAD + pitch work. */
  pushFrame(frame: GateFrame): boolean {
    this.read(frame);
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

interface ResampleKernel {
  half: number;
  taps: number;
  phases: number;
  exactInt: boolean;
  table: Float32Array;
}

const RESAMPLE_PHASES = 64;
const kernelCache = new Map<string, ResampleKernel>();

function resampleKernel(inRate: number, outRate: number): ResampleKernel {
  const key = `${inRate}|${outRate}`;
  const hit = kernelCache.get(key);
  if (hit) return hit;
  const ratio = inRate / outRate;
  const exactInt = Math.abs(ratio - Math.round(ratio)) < 1e-6;
  const half = Math.ceil(ratio * 6);
  const taps = half * 2 + 1;
  const phases = exactInt ? 1 : RESAMPLE_PHASES;
  const rows = exactInt ? 1 : phases + 1;
  const table = new Float32Array(rows * taps);
  for (let p = 0; p < rows; p++) {
    const frac = exactInt ? 0 : p / phases;
    const rowOff = p * taps;
    let weight = 0;
    for (let k = -half; k <= half; k++) {
      const d = k - frac;
      const x = d / ratio;
      const w =
        (Math.abs(x) < 1e-6 ? 1 : Math.sin(Math.PI * x) / (Math.PI * x)) *
        (0.5 + 0.5 * Math.cos((Math.PI * d) / (half + 1)));
      table[rowOff + k + half] = w;
      weight += w;
    }
    const inv = 1 / weight;
    for (let t = 0; t < taps; t++) table[rowOff + t] = table[rowOff + t]! * inv;
  }
  const kernel: ResampleKernel = { half, taps, phases, exactInt, table };
  if (kernelCache.size >= 16) {
    const oldest = kernelCache.keys().next().value;
    if (oldest !== undefined) kernelCache.delete(oldest);
  }
  kernelCache.set(key, kernel);
  return kernel;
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
  const { half, taps, phases, exactInt, table } = resampleKernel(rate, 16000);
  const srcLen = src.length;
  const out = new Float32Array(Math.floor(srcLen / ratio));
  for (let i = 0; i < out.length; i++) {
    const mid = i * ratio;
    const c = exactInt ? Math.round(mid) : Math.floor(mid);
    const rowOff = exactInt ? 0 : Math.round((mid - c) * phases) * taps;
    let sum = 0;
    for (let t = 0; t < taps; t++) {
      const idx = c - half + t;
      if (idx >= 0 && idx < srcLen) sum += table[rowOff + t]! * src[idx]!;
    }
    out[i] = sum;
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
