import { server, token } from "../../api";

export interface LiveScreenFrame {
  mime: string;
  data: string;
  info?: string;
  hash?: string;
}

interface WireScreenPayload {
  mime?: string;
  data?: string;
  info?: string;
  hash?: string;
  unchanged?: boolean;
}

export const RECONNECT_QUIET_MS = 3_000;
export const POLL_INTERVAL_MS = 200;
export const POLL_RETRY_STREAM_MS = 10_000;
export const EARLY_STREAM_CLOSE_MS = 1_000;
const WATCHDOG_INTERVAL_MS = 500;
const ERROR_BACKOFF_MS = [250, 500, 1_000, 2_000];

type Uint8ArrayWithFromBase64 = Uint8ArrayConstructor & {
  fromBase64?: (str: string) => Uint8Array<ArrayBuffer>;
};

export function base64ToBlob(mime: string, b64: string): Blob {
  const clean = b64.includes(",") ? b64.slice(b64.indexOf(",") + 1) : b64;
  const fromBase64 = (Uint8Array as Uint8ArrayWithFromBase64).fromBase64;
  if (typeof fromBase64 === "function") {
    return new Blob([fromBase64(clean)], { type: mime || "image/jpeg" });
  }
  const bin = atob(clean);
  const len = bin.length;
  const bytes = new Uint8Array(len);
  for (let i = 0; i < len; i++) {
    bytes[i] = bin.charCodeAt(i);
  }
  return new Blob([bytes], { type: mime || "image/jpeg" });
}

export interface FramePresenterOptions {
  onSwap: (objectUrl: string, frame: LiveScreenFrame) => void;
  createObjectURL?: (blob: Blob) => string;
  revokeObjectURL?: (url: string) => void;
  decodeImage?: (url: string) => Promise<void>;
}

function defaultDecodeImage(url: string): Promise<void> {
  if (typeof Image === "undefined") return Promise.resolve();
  const img = new Image();
  img.src = url;
  if (typeof img.decode === "function") {
    return img.decode().catch(() => undefined);
  }
  return Promise.resolve();
}

/**
 * Decodes incoming frames off the hot path via Blob + Object URL + Image.decode(),
 * swaps onto the target <img> without React re-renders, coalesces superseded frames
 * (latest-frame-wins), and revokes every previous or dropped Object URL.
 *
 * Frequency x cardinality: 1 open LiveWindow x ~5 frames/sec.
 */
export class FramePresenter {
  private readonly onSwap: (objectUrl: string, frame: LiveScreenFrame) => void;
  private readonly createUrl: (blob: Blob) => string;
  private readonly revokeUrl: (url: string) => void;
  private readonly decodeImg: (url: string) => Promise<void>;

  private currentUrl: string | null = null;
  private pending: LiveScreenFrame | null = null;
  private decoding = false;
  private decodingHash: string | undefined;
  private disposed = false;
  private lastHash: string | undefined;

  constructor(opts: FramePresenterOptions) {
    this.onSwap = opts.onSwap;
    this.createUrl = opts.createObjectURL ?? ((b) => URL.createObjectURL(b));
    this.revokeUrl = opts.revokeObjectURL ?? ((u) => URL.revokeObjectURL(u));
    this.decodeImg = opts.decodeImage ?? defaultDecodeImage;
  }

  present(frame: LiveScreenFrame): void {
    if (this.disposed || !frame.data) return;
    if (this.decoding) {
      if (frame.hash && frame.hash === this.decodingHash) {
        // The frame currently decoding is already this one; clear any superseded pending frame.
        this.pending = null;
        return;
      }
      this.pending = frame;
      return;
    }
    if (frame.hash && frame.hash === this.lastHash && this.currentUrl !== null) {
      this.pending = null;
      return;
    }
    this.pending = frame;
    void this.drain();
  }

  private async drain(): Promise<void> {
    this.decoding = true;
    try {
      while (!this.disposed && this.pending) {
        const frame = this.pending;
        this.pending = null;
        this.decodingHash = frame.hash;

        let nextUrl: string;
        try {
          const blob = base64ToBlob(frame.mime, frame.data);
          nextUrl = this.createUrl(blob);
        } catch {
          this.decodingHash = undefined;
          continue;
        }

        await this.decodeImg(nextUrl);

        if (this.disposed) {
          this.revokeUrl(nextUrl);
          break;
        }

        // Always show the decoded frame even if a newer one arrived while decoding,
        // so slow decoding still makes forward progress, then pick up the newest pending one.
        const prevUrl = this.currentUrl;
        this.currentUrl = nextUrl;
        this.lastHash = frame.hash;
        this.decodingHash = undefined;
        this.onSwap(nextUrl, frame);
        if (prevUrl) this.revokeUrl(prevUrl);
      }
    } finally {
      this.decoding = false;
      this.decodingHash = undefined;
    }
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.pending = null;
    if (this.currentUrl) {
      this.revokeUrl(this.currentUrl);
      this.currentUrl = null;
    }
  }
}

export interface LiveScreenClientOptions {
  sessionId: string;
  getWatch?: () => boolean;
  onFrame: (frame: LiveScreenFrame) => void;
  onReconnectingChange?: (reconnecting: boolean) => void;
  fetchImpl?: typeof fetch;
  now?: () => number;
  baseUrl?: () => string;
  getToken?: () => string | null;
  isHidden?: () => boolean;
  pollIntervalMs?: number;
  reconnectQuietMs?: number;
  pollRetryStreamMs?: number;
  earlyStreamCloseMs?: number;
  earlyStreamFloorMs?: number;
}

/**
 * Streams frames from `GET /api/computer/screen/stream?session_id=...` (NDJSON, >=5 fps),
 * reconnects cleanly across the daemon's 5 s token-recheck boundary with no flicker or gap,
 * falls back to `POST /api/computer/screen` with `session_id` if the stream fails, pauses
 * immediately when hidden or stopped, and signals a quiet reconnecting state after 3 s
 * with no answer (unchanged frames count as answers).
 *
 * Frequency x cardinality: 1 active live window x 1 HTTP stream (or 5 polls/sec on fallback).
 */
export class LiveScreenClient {
  private readonly sessionId: string;
  private readonly getWatch: () => boolean;
  private readonly onFrame: (frame: LiveScreenFrame) => void;
  private readonly onReconnectingChange?: (reconnecting: boolean) => void;
  private readonly fetchImpl: typeof fetch;
  private readonly now: () => number;
  private readonly baseUrl: () => string;
  private readonly getToken: () => string | null;
  private readonly isHidden: () => boolean;
  private readonly pollIntervalMs: number;
  private readonly reconnectQuietMs: number;
  private readonly pollRetryStreamMs: number;
  private readonly earlyStreamCloseMs: number;
  private readonly earlyStreamFloorMs: number;

  private running = false;
  private paused = false;
  private controller: AbortController | null = null;
  private sleepTimer: ReturnType<typeof setTimeout> | null = null;
  private sleepResolve: (() => void) | null = null;
  private watchdogTimer: ReturnType<typeof setInterval> | null = null;
  private onVisChange: (() => void) | null = null;

  private lastAnswerAt = 0;
  private reconnecting = false;
  private lastHash: string | undefined;
  private streamUnsupported = false;
  private pollUntil = 0;
  private errorStreak = 0;
  private earlyCloseStreak = 0;
  private loopGen = 0;
  private frameEpoch = 0;
  private nextActionToken = 0;
  private lastAppliedActionToken = 0;
  private actionRestartRequested = false;

  constructor(opts: LiveScreenClientOptions) {
    this.sessionId = opts.sessionId;
    this.getWatch = opts.getWatch ?? (() => true);
    this.onFrame = opts.onFrame;
    this.onReconnectingChange = opts.onReconnectingChange;
    this.fetchImpl = opts.fetchImpl ?? ((input, init) => fetch(input, init));
    this.now = opts.now ?? (() => Date.now());
    this.baseUrl = opts.baseUrl ?? server;
    this.getToken = opts.getToken ?? token;
    this.isHidden = opts.isHidden ?? (() => typeof document !== "undefined" && document.hidden);
    this.pollIntervalMs = opts.pollIntervalMs ?? POLL_INTERVAL_MS;
    this.reconnectQuietMs = opts.reconnectQuietMs ?? RECONNECT_QUIET_MS;
    this.pollRetryStreamMs = opts.pollRetryStreamMs ?? POLL_RETRY_STREAM_MS;
    this.earlyStreamCloseMs = opts.earlyStreamCloseMs ?? EARLY_STREAM_CLOSE_MS;
    this.earlyStreamFloorMs = opts.earlyStreamFloorMs ?? ERROR_BACKOFF_MS[0]!;
  }

  start(): void {
    if (this.running) return;
    this.running = true;
    this.lastAnswerAt = this.now();
    this.setReconnecting(false);

    if (typeof document !== "undefined" && typeof document.addEventListener === "function") {
      this.onVisChange = () => {
        if (!this.running) return;
        if (this.isHidden()) {
          this.pause();
        } else {
          this.resume();
        }
      };
      document.addEventListener("visibilitychange", this.onVisChange);
    }

    if (this.isHidden()) {
      this.paused = true;
      return;
    }

    this.paused = false;
    this.startWatchdog();
    const gen = ++this.loopGen;
    void this.runLoop(gen);
  }

  stop(): void {
    if (!this.running) return;
    this.running = false;
    this.paused = false;
    this.loopGen += 1;
    this.abortInFlight();
    this.clearSleep();
    this.stopWatchdog();
    if (this.onVisChange && typeof document !== "undefined" && typeof document.removeEventListener === "function") {
      document.removeEventListener("visibilitychange", this.onVisChange);
    }
    this.onVisChange = null;
    this.setReconnecting(false);
  }

  /** Reserve a monotonic token when starting a takeover action so out-of-order responses never regress. */
  beginAction(): number {
    this.nextActionToken += 1;
    return this.nextActionToken;
  }

  /**
   * Push a frame returned directly by an immediate takeover action (`computerAct`).
   * Advances `frameEpoch` and restarts any in-flight stream/poll so a late frame captured
   * before the click cannot overwrite the newer post-action frame.
   */
  pushImmediateFrame(frame: LiveScreenFrame, actionToken?: number): void {
    if (!this.running || !frame.data) return;
    if (actionToken !== undefined) {
      if (actionToken < this.lastAppliedActionToken) return;
      this.lastAppliedActionToken = actionToken;
    }
    this.frameEpoch += 1;
    this.markAnswer();
    if (frame.hash) this.lastHash = frame.hash;
    this.onFrame(frame);
    if (this.controller) {
      this.actionRestartRequested = true;
      this.abortInFlight();
    }
  }

  private pause(): void {
    if (this.paused) return;
    this.paused = true;
    this.loopGen += 1;
    this.abortInFlight();
    this.clearSleep();
    this.stopWatchdog();
  }

  private resume(): void {
    if (!this.running || !this.paused) return;
    this.paused = false;
    this.lastAnswerAt = this.now();
    this.errorStreak = 0;
    this.setReconnecting(false);
    this.startWatchdog();
    const gen = ++this.loopGen;
    void this.runLoop(gen);
  }

  private setReconnecting(next: boolean): void {
    if (this.reconnecting === next) return;
    this.reconnecting = next;
    this.onReconnectingChange?.(next);
  }

  private markAnswer(): void {
    this.lastAnswerAt = this.now();
    this.errorStreak = 0;
    this.setReconnecting(false);
  }

  private startWatchdog(): void {
    this.stopWatchdog();
    const step = Math.min(WATCHDOG_INTERVAL_MS, Math.max(50, Math.floor(this.reconnectQuietMs / 4)));
    this.watchdogTimer = setInterval(() => {
      if (!this.running || this.paused) return;
      if (this.now() - this.lastAnswerAt >= this.reconnectQuietMs) {
        this.setReconnecting(true);
      }
    }, step);
  }

  private stopWatchdog(): void {
    if (this.watchdogTimer !== null) {
      clearInterval(this.watchdogTimer);
      this.watchdogTimer = null;
    }
  }

  private abortInFlight(): void {
    if (this.controller) {
      this.controller.abort();
      this.controller = null;
    }
  }

  private clearSleep(): void {
    if (this.sleepTimer !== null) {
      clearTimeout(this.sleepTimer);
      this.sleepTimer = null;
    }
    if (this.sleepResolve) {
      const resolve = this.sleepResolve;
      this.sleepResolve = null;
      resolve();
    }
  }

  private sleep(ms: number): Promise<void> {
    if (!this.running || this.paused || ms <= 0) return Promise.resolve();
    return new Promise((resolve) => {
      this.sleepResolve = resolve;
      this.sleepTimer = setTimeout(() => {
        this.sleepTimer = null;
        this.sleepResolve = null;
        resolve();
      }, ms);
    });
  }

  private authHeaders(extra?: Record<string, string>): Record<string, string> {
    const headers: Record<string, string> = { ...extra };
    const bearer = this.getToken();
    if (bearer) headers.authorization = `Bearer ${bearer}`;
    return headers;
  }

  private handlePayload(payload: WireScreenPayload): void {
    this.markAnswer();
    if (payload.hash) this.lastHash = payload.hash;
    if (!payload.unchanged && payload.data) {
      this.onFrame({
        mime: payload.mime || "image/jpeg",
        data: payload.data,
        info: payload.info,
        hash: payload.hash,
      });
    }
  }

  private async runLoop(gen: number): Promise<void> {
    while (this.running && !this.paused && this.loopGen === gen) {
      const shouldPoll = this.streamUnsupported || this.now() < this.pollUntil;
      if (!shouldPoll) {
        const outcome = await this.consumeStream(gen);
        if (!this.running || this.paused || this.loopGen !== gen) break;
        if (outcome === "action_restart") {
          // A takeover action already updated the frame; open a fresh stream immediately.
          continue;
        }
        if (outcome === "reconnect") {
          // Clean 5 s boundary: reconnect immediately with no flicker or gap.
          this.earlyCloseStreak = 0;
          continue;
        }
        if (outcome === "reconnect_early") {
          // Stream ended before the normal boundary: apply a floor/backoff so we never spin in a tight loop.
          const step = Math.min(this.earlyCloseStreak, ERROR_BACKOFF_MS.length - 1);
          const delay = Math.max(this.earlyStreamFloorMs, ERROR_BACKOFF_MS[step]!);
          this.earlyCloseStreak += 1;
          await this.sleep(delay);
          continue;
        }
        if (outcome === "unsupported") {
          this.streamUnsupported = true;
        } else {
          this.pollUntil = this.now() + this.pollRetryStreamMs;
        }
      }

      const pollOk = await this.pollOnce(gen);
      if (!this.running || this.paused || this.loopGen !== gen) break;
      if (this.actionRestartRequested) {
        this.actionRestartRequested = false;
        continue;
      }
      if (pollOk) {
        await this.sleep(this.pollIntervalMs);
      } else {
        const delay = ERROR_BACKOFF_MS[Math.min(this.errorStreak, ERROR_BACKOFF_MS.length - 1)]!;
        this.errorStreak += 1;
        await this.sleep(delay);
      }
    }
  }

  private async consumeStream(
    gen: number,
  ): Promise<"reconnect" | "reconnect_early" | "action_restart" | "fallback" | "unsupported"> {
    const controller = new AbortController();
    this.controller = controller;
    const epoch = this.frameEpoch;
    const startedAt = this.now();
    const baseStreamUrl = `${this.baseUrl()}/api/computer/screen/stream?session_id=${encodeURIComponent(this.sessionId)}`;
    const url = this.lastHash ? `${baseStreamUrl}&since_hash=${encodeURIComponent(this.lastHash)}` : baseStreamUrl;
    try {
      const res = await this.fetchImpl(url, {
        method: "GET",
        headers: this.authHeaders(),
        signal: controller.signal,
      });
      if (!this.running || this.paused || this.loopGen !== gen) return "fallback";
      if (this.actionRestartRequested || epoch !== this.frameEpoch) {
        this.actionRestartRequested = false;
        return "action_restart";
      }
      if (res.status === 404 || res.status === 405 || res.status === 501) {
        return "unsupported";
      }
      if (!res.ok || !res.body) {
        return "fallback";
      }

      const reader = res.body.getReader();
      const decoder = new TextDecoder();
      let buf = "";
      let gotLine = false;

      while (this.running && !this.paused && this.loopGen === gen) {
        const { done, value } = await reader.read();
        if (this.actionRestartRequested || epoch !== this.frameEpoch) {
          this.actionRestartRequested = false;
          return "action_restart";
        }
        if (done) break;
        if (!value) continue;
        buf += decoder.decode(value, { stream: true });
        let nl = buf.indexOf("\n");
        while (nl >= 0) {
          const line = buf.slice(0, nl).trim();
          buf = buf.slice(nl + 1);
          if (line) {
            try {
              const parsed = JSON.parse(line) as WireScreenPayload;
              gotLine = true;
              if (epoch === this.frameEpoch) this.handlePayload(parsed);
            } catch {
              // Skip malformed line.
            }
          }
          nl = buf.indexOf("\n");
        }
      }

      const tail = (buf + decoder.decode()).trim();
      if (tail && this.running && !this.paused && this.loopGen === gen && epoch === this.frameEpoch) {
        try {
          const parsed = JSON.parse(tail) as WireScreenPayload;
          gotLine = true;
          this.handlePayload(parsed);
        } catch {
          // Ignore trailing partial line on abrupt close.
        }
      }

      if (this.actionRestartRequested || epoch !== this.frameEpoch) {
        this.actionRestartRequested = false;
        return "action_restart";
      }
      if (!gotLine) return "fallback";
      const elapsed = this.now() - startedAt;
      return elapsed >= this.earlyStreamCloseMs ? "reconnect" : "reconnect_early";
    } catch {
      if (this.actionRestartRequested || epoch !== this.frameEpoch) {
        this.actionRestartRequested = false;
        return "action_restart";
      }
      return "fallback";
    } finally {
      if (this.controller === controller) this.controller = null;
    }
  }

  private async pollOnce(gen: number): Promise<boolean> {
    const controller = new AbortController();
    this.controller = controller;
    const epoch = this.frameEpoch;
    const url = `${this.baseUrl()}/api/computer/screen`;
    try {
      const res = await this.fetchImpl(url, {
        method: "POST",
        headers: this.authHeaders({ "content-type": "application/json" }),
        body: JSON.stringify({
          compact: true,
          since_hash: this.lastHash,
          watch: this.getWatch(),
          session_id: this.sessionId,
        }),
        signal: controller.signal,
      });
      if (!this.running || this.paused || this.loopGen !== gen) return false;
      if (epoch !== this.frameEpoch) return true;
      if (!res.ok) return false;
      const parsed = (await res.json()) as WireScreenPayload;
      if (!this.running || this.paused || this.loopGen !== gen) return false;
      if (epoch !== this.frameEpoch) return true;
      this.handlePayload(parsed);
      return true;
    } catch {
      return false;
    } finally {
      if (this.controller === controller) this.controller = null;
    }
  }
}
