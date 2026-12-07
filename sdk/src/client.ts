import { parseSseStream } from "./sse.js";
import type {
  AuthStatus,
  ClientOptions,
  CompactionSnapshot,
  EnrolledRunner,
  LoginResponse,
  PreviewPortalResponse,
  RunSummary,
  SessionTreeResponse,
  ShareLinkResponse,
  StreamEvent,
} from "./types.js";

export class TaskmasterError extends Error {
  constructor(
    public readonly status: number,
    message: string,
  ) {
    super(message);
    this.name = "TaskmasterError";
  }
}

export class TaskmasterClient {
  private baseUrl: string;
  private token?: string;
  private project?: string;
  private csrfToken?: string;
  private fetchImpl: typeof fetch;

  constructor(options: ClientOptions) {
    this.baseUrl = options.baseUrl.replace(/\/+$/, "");
    this.token = options.token;
    this.project = options.project;
    this.csrfToken = options.csrfToken;
    this.fetchImpl = options.fetchImpl ?? globalThis.fetch.bind(globalThis);
  }

  setToken(token: string | undefined) {
    this.token = token;
  }

  setProject(project: string | undefined) {
    this.project = project;
  }

  private headers(extra?: Record<string, string>): Record<string, string> {
    const out: Record<string, string> = {
      Accept: "application/json",
      ...extra,
    };
    if (this.token) out["Authorization"] = `Bearer ${this.token}`;
    if (this.project) out["X-Taskmaster-Project"] = this.project;
    if (this.csrfToken) out["X-TM-CSRF"] = this.csrfToken;
    return out;
  }

  private async request<T>(method: "GET" | "POST", path: string, body?: unknown): Promise<T> {
    const headers = this.headers(body !== undefined ? { "Content-Type": "application/json" } : undefined);
    const res = await this.fetchImpl(`${this.baseUrl}${path}`, {
      method,
      headers,
      body: body !== undefined ? JSON.stringify(body) : undefined,
    });
    const text = await res.text();
    let parsed: Record<string, unknown> = {};
    if (text) {
      try {
        parsed = JSON.parse(text) as Record<string, unknown>;
      } catch {
        parsed = { raw: text };
      }
    }
    if (!res.ok) {
      const msg = typeof parsed.error === "string" ? parsed.error : `HTTP ${res.status}`;
      throw new TaskmasterError(res.status, msg);
    }
    return parsed as T;
  }

  // --- Auth & Direct Remote Control ---

  health() {
    return this.request<{ ok: boolean; version: string; auth: Record<string, unknown> }>("GET", "/api/health");
  }

  authStatus() {
    return this.request<AuthStatus>("GET", "/api/auth/status");
  }

  async setupOwner(username: string, password: string, options?: { label?: string; public_url?: string }) {
    const res = await this.request<LoginResponse>("POST", "/api/auth/setup", {
      username,
      password,
      label: options?.label ?? "SDK Client",
      kind: "cli",
      public_url: options?.public_url,
    });
    this.token = res.token;
    this.csrfToken = res.csrf_token;
    return res;
  }

  async login(username: string, password: string, label = "SDK Client") {
    const res = await this.request<LoginResponse>("POST", "/api/auth/login", {
      username,
      password,
      label,
      kind: "cli",
    });
    this.token = res.token;
    this.csrfToken = res.csrf_token;
    return res;
  }

  async logout() {
    const res = await this.request<{ ok: boolean; revoked: boolean }>("POST", "/api/auth/logout", {});
    this.token = undefined;
    this.csrfToken = undefined;
    return res;
  }

  setPublicUrl(publicUrl: string | null) {
    return this.request<{ ok: boolean; public_url: string | null }>("POST", "/api/auth/public-url", {
      public_url: publicUrl,
    });
  }

  // --- Runs, Streaming, Session Tree, Handoff & Compaction ---

  listRuns() {
    return this.request<{ runs: RunSummary[] }>("GET", "/api/runs");
  }

  startRun(body: { prompt?: string; mode?: "agent" | "plan"; yes?: boolean; roles?: Record<string, string>; [k: string]: unknown }) {
    return this.request<{ id: string }>("POST", "/api/runs", body);
  }

  getRun(id: string) {
    return this.request<Record<string, unknown>>("GET", `/api/runs/${encodeURIComponent(id)}`);
  }

  async *streamRun(id: string, opts?: { after?: number; signal?: AbortSignal }): AsyncGenerator<StreamEvent> {
    const qs = new URLSearchParams();
    if (opts?.after !== undefined) qs.set("after", String(opts.after));
    if (this.project) qs.set("project", this.project);
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    const res = await this.fetchImpl(`${this.baseUrl}/api/runs/${encodeURIComponent(id)}/stream${suffix}`, {
      headers: this.headers({ Accept: "text/event-stream" }),
      signal: opts?.signal,
    });
    if (!res.ok) {
      throw new TaskmasterError(res.status, `Stream failed with HTTP ${res.status}`);
    }
    yield* parseSseStream(res, opts?.signal);
  }

  handoffRun(id: string, body: { roles?: Record<string, string>; models?: Record<string, string | null>; force_live?: boolean }) {
    return this.request<Record<string, unknown>>("POST", `/api/runs/${encodeURIComponent(id)}/handoff`, body);
  }

  sessionTree(id: string) {
    return this.request<SessionTreeResponse>("GET", `/api/runs/${encodeURIComponent(id)}/tree`);
  }

  compactRun(id: string, body?: { keep_recent?: number; max_summary_chars?: number }) {
    return this.request<{ compaction: CompactionSnapshot }>(
      "POST",
      `/api/runs/${encodeURIComponent(id)}/compact`,
      body ?? {},
    );
  }

  // --- Preview Portals & Trajectory Shares ---

  createPreviewPortal(runId: string, body?: { label?: string; ttl_secs?: number }) {
    return this.request<PreviewPortalResponse>(
      "POST",
      `/api/runs/${encodeURIComponent(runId)}/preview/portal`,
      body ?? {},
    );
  }

  createShareLink(runId: string, body?: { title?: string; ttl_secs?: number }) {
    return this.request<ShareLinkResponse>(
      "POST",
      `/api/runs/${encodeURIComponent(runId)}/share`,
      body ?? {},
    );
  }

  readPublicShare(shareId: string, sig: string) {
    return this.request<{ meta: Record<string, unknown>; bundle: Record<string, unknown> }>(
      "GET",
      `/api/share/${encodeURIComponent(shareId)}?sig=${encodeURIComponent(sig)}`,
    );
  }

  // --- Self-Hosted Orbs Remote Runner Mesh ---

  enrollRunner(body?: { label?: string; labels?: string[]; max_parallel?: number; ttl_secs?: number }) {
    return this.request<{ enrollment: Record<string, unknown>; hub_url: string; join_command: string }>(
      "POST",
      "/api/runners/enroll",
      body ?? {},
    );
  }

  listEnrolledRunners() {
    return this.request<{ runners: EnrolledRunner[]; jobs: Record<string, unknown>[] }>("GET", "/api/runners/enrolled");
  }

  dispatchRunnerJob(runnerId: string, body: { prompt: string; kind?: string; run_id?: string; payload?: unknown }) {
    return this.request<{ job: Record<string, unknown> }>(
      "POST",
      `/api/runners/${encodeURIComponent(runnerId)}/dispatch`,
      body,
    );
  }

  // --- Hooks, Plugins, Streamable HTTP MCP Hub, Evals & Open Errorography ---

  listHooks() {
    return this.request<{ exists: boolean; trusted: boolean; hooks: Record<string, unknown>[] }>("GET", "/api/hooks");
  }

  listPlugins() {
    return this.request<{ plugins: Record<string, unknown>[] }>("GET", "/api/plugins");
  }

  listMcpServers() {
    return this.request<{ servers: Record<string, unknown>[] }>("GET", "/api/mcp");
  }

  probeMcpServer(name: string) {
    return this.request<{ server: string; tools: Record<string, unknown>[] }>(
      "POST",
      `/api/mcp/${encodeURIComponent(name)}/probe`,
      {},
    );
  }

  runEvalSuite(body: { suite_dir?: string; command?: string; format?: string }) {
    return this.request<Record<string, unknown>>("POST", "/api/eval/run", body);
  }

  syncErrorography() {
    return this.request<Record<string, unknown>>("POST", "/api/errorography/sync", {});
  }
}
