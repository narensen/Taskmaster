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
const WATCHDOG_INTERVAL_MS = 500;
const ERROR_BACKOFF_MS = [250, 500, 1_000, 2_000];

export function base64ToBlob(mime: string, b64: string): Blob {
  const clean = b64.includes(",") ? b64.slice(b64.indexOf(",") + 1) : b64;
  const bin = atob(clean);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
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
    if (frame.hash && frame.hash === this.lastHash && this.currentUrl !== null) return;
    this.pending = frame;
    if (!this.decoding) {
      void this.drain();
    }
  }

  private async drain(): Promise<void> {
    this.decoding = true;
    try {
      while (!this.disposed && this.pending) {
        const frame = this.pending;
        this.pending = null;

        let nextUrl: string;
        try {
          const blob = base64ToBlob(frame.mime, frame.data);
          nextUrl = this.createUrl(blob);
        } catch {
          continue;
        }

        await this.decodeImg(nextUrl);

        if (this.disposed || this.pending !== null) {
          // Superseded while decoding or closed: free immediately.
          this.revokeUrl(nextUrl);
          continue;
        }

        const prevUrl = this.currentUrl;
        this.currentUrl = nextUrl;
        this.lastHash = frame.hash;
        this.onSwap(nextUrl, frame);
        if (prevUrl) this.revokeUrl(prevUrl);
      }
    } finally {
      this.decoding = false;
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
  private loopGen = 0;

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

  /** Push a frame returned directly by an immediate takeover action (`computerAct`). */
  pushImmediateFrame(frame: LiveScreenFrame): void {
    if (!this.running || !frame.data) return;
    this.markAnswer();
    if (frame.hash) this.lastHash = frame.hash;
    this.onFrame(frame);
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
        if (outcome === "reconnect") {
          // Clean 5 s boundary: reconnect immediately with no flicker or gap.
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
      if (pollOk) {
        await this.sleep(this.pollIntervalMs);
      } else {
        const delay = ERROR_BACKOFF_MS[Math.min(this.errorStreak, ERROR_BACKOFF_MS.length - 1)]!;
        this.errorStreak += 1;
        await this.sleep(delay);
      }
    }
  }

  private async consumeStream(gen: number): Promise<"reconnect" | "fallback" | "unsupported"> {
    const controller = new AbortController();
    this.controller = controller;
    const url = `${this.baseUrl()}/api/computer/screen/stream?session_id=${encodeURIComponent(this.sessionId)}`;
    try {
      const res = await this.fetchImpl(url, {
        method: "GET",
        headers: this.authHeaders(),
        signal: controller.signal,
      });
      if (!this.running || this.paused || this.loopGen !== gen) return "fallback";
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
              this.handlePayload(parsed);
            } catch {
              // Skip malformed line.
            }
          }
          nl = buf.indexOf("\n");
        }
      }

      const tail = (buf + decoder.decode()).trim();
      if (tail && this.running && !this.paused && this.loopGen === gen) {
        try {
          const parsed = JSON.parse(tail) as WireScreenPayload;
          gotLine = true;
          this.handlePayload(parsed);
        } catch {
          // Ignore trailing partial line on abrupt close.
        }
      }

      return gotLine ? "reconnect" : "fallback";
    } catch {
      return "fallback";
    } finally {
      if (this.controller === controller) this.controller = null;
    }
  }

  private async pollOnce(gen: number): Promise<boolean> {
    const controller = new AbortController();
    this.controller = controller;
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
      if (!res.ok) return false;
      const parsed = (await res.json()) as WireScreenPayload;
      if (!this.running || this.paused || this.loopGen !== gen) return false;
      this.handlePayload(parsed);
      return true;
    } catch {
      return false;
    } finally {
      if (this.controller === controller) this.controller = null;
    }
  }
}
