import type {
  AcpAgentInfo,
  AgentEntry,
  ApprovalItem,
  IssueSummary,
  MachineProfile,
  NativeProviderInfo,
  PreviewStatus,
  ProjectSummary,
  RunDetail,
  RunSummary,
  TransportTier,
} from "../types";
import { normalizeBaseUrl, probeMachineTier } from "../store/machineLogic";

export interface StreamHandlers {
  onEvent?: (event: unknown, id?: string) => void;
  onAgent?: (entry: AgentEntry) => void;
  onIdle?: (phase: string) => void;
  onError?: (err: Error) => void;
}

export interface StreamSubscription {
  close: () => void;
}

export interface ClientTransportMeta {
  tier: TransportTier;
  endpoint?: string;
  latencyMs?: number;
}

/**
 * 3-tier smart auto-connect client for Taskmaster daemons:
 * - Tier 1 (Direct LAN / Tailscale): Sub-25ms direct HTTP + incremental SSE with `X-Taskmaster-Project`
 * - Tier 2 (Supabase Realtime): Live Phoenix WebSocket updates when away from LAN/Tailscale
 * - Tier 3 (Supabase Durable Queue): `tm_commands` request/response queue with automatic project scoping
 */
export class TaskmasterClient {
  private machine: MachineProfile;
  private fetchImpl: typeof fetch;

  constructor(machine: MachineProfile, fetchImpl: typeof fetch = fetch) {
    this.machine = { ...machine };
    this.fetchImpl = fetchImpl;
  }

  get profile(): MachineProfile {
    return this.machine;
  }

  get transportMeta(): ClientTransportMeta {
    return {
      tier: this.machine.tier,
      endpoint: this.machine.activeEndpoint,
      latencyMs: this.machine.latencyMs,
    };
  }

  setProject(projectPath: string | undefined): void {
    this.machine = { ...this.machine, activeProject: projectPath };
  }

  async refreshTier(): Promise<MachineProfile> {
    const probe = await probeMachineTier(this.machine, this.fetchImpl);
    this.machine = {
      ...this.machine,
      tier: probe.tier,
      activeEndpoint: probe.activeEndpoint,
      latencyMs: probe.latencyMs,
      online: probe.online,
      lastSeenAt: probe.online ? new Date().toISOString() : this.machine.lastSeenAt,
    };
    return this.machine;
  }

  /** Exchange a one-time pairing code for a device bearer token (`POST /api/pair`). */
  async pairWithCode(code: string, label = "Taskmaster Mobile"): Promise<string> {
    const base = this.directBase();
    if (!base) {
      throw new Error("No direct LAN or Tailscale URL configured for pairing.");
    }
    const res = await this.fetchImpl(`${base}/api/pair`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ code: code.trim(), label, kind: "phone" }),
    });
    const data = (await res.json()) as { token?: string; error?: string };
    if (!res.ok || !data.token) {
      throw new Error(data.error || `Pairing failed (${res.status})`);
    }
    this.machine = {
      ...this.machine,
      token: data.token,
      tier: "direct",
      activeEndpoint: base,
      online: true,
    };
    return data.token;
  }

  private directBase(): string | undefined {
    if (this.machine.tier === "direct" && this.machine.activeEndpoint) {
      return normalizeBaseUrl(this.machine.activeEndpoint);
    }
    const raw = this.machine.directUrl || this.machine.tailscaleUrl;
    return raw ? normalizeBaseUrl(raw) : undefined;
  }

  private canDirect(): boolean {
    return Boolean(this.directBase() && this.machine.token && this.machine.tier === "direct");
  }

  private canSupabase(): boolean {
    return Boolean(
      this.machine.supabaseUrl &&
        this.machine.supabaseAnonKey &&
        this.machine.supabaseMachineId
    );
  }

  private directHeaders(extra?: Record<string, string>): Record<string, string> {
    const headers: Record<string, string> = {
      "Content-Type": "application/json",
      ...extra,
    };
    if (this.machine.token) {
      headers.Authorization = `Bearer ${this.machine.token}`;
    }
    if (this.machine.activeProject) {
      headers["X-Taskmaster-Project"] = this.machine.activeProject;
    }
    return headers;
  }

  private async directJson<T>(
    path: string,
    init?: { method?: "GET" | "POST"; body?: unknown }
  ): Promise<T> {
    const base = this.directBase();
    if (!base) throw new Error("Direct daemon endpoint is unavailable.");
    const res = await this.fetchImpl(`${base}${path}`, {
      method: init?.method ?? "GET",
      headers: this.directHeaders(),
      body: init?.body !== undefined ? JSON.stringify(init.body) : undefined,
    });
    const text = await res.text();
    let parsed: Record<string, unknown> = {};
    try {
      parsed = text ? (JSON.parse(text) as Record<string, unknown>) : {};
    } catch {
      parsed = { error: text };
    }
    if (!res.ok) {
      throw new Error(String(parsed.error || `Request failed (${res.status})`));
    }
    return parsed as T;
  }

  /** Tier 3 durable Supabase command queue (`tm_commands` insert + poll result). */
  private async sendRelayCommand<T>(
    kind: string,
    payload: Record<string, unknown> = {},
    timeoutMs = 15000
  ): Promise<T> {
    if (!this.canSupabase()) {
      throw new Error("Supabase Cloud Relay is not configured for this machine.");
    }
    const base = normalizeBaseUrl(this.machine.supabaseUrl!);
    const headers = {
      "Content-Type": "application/json",
      apikey: this.machine.supabaseAnonKey!,
      Authorization: `Bearer ${this.machine.supabasePhoneToken || this.machine.supabaseAnonKey!}`,
      Prefer: "return=representation",
    };
    const scopedPayload =
      this.machine.activeProject && !payload.project && kind !== "project.open"
        ? { ...payload, project: this.machine.activeProject }
        : payload;

    const createRes = await this.fetchImpl(`${base}/rest/v1/tm_commands`, {
      method: "POST",
      headers,
      body: JSON.stringify({
        machine_id: this.machine.supabaseMachineId,
        kind,
        payload_json: scopedPayload,
        status: "pending",
      }),
    });
    if (!createRes.ok) {
      throw new Error(`Cloud command queue rejected (${createRes.status})`);
    }
    const inserted = (await createRes.json()) as Array<{ id: string }>;
    const commandId = inserted[0]?.id;
    if (!commandId) {
      throw new Error("Cloud command did not return an id");
    }

    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 450));
      const pollRes = await this.fetchImpl(
        `${base}/rest/v1/tm_commands?id=eq.${encodeURIComponent(
          commandId
        )}&select=status,result_json,error`,
        { headers }
      );
      if (!pollRes.ok) continue;
      const rows = (await pollRes.json()) as Array<{
        status: string;
        result_json?: unknown;
        error?: string | null;
      }>;
      const row = rows[0];
      if (!row) continue;
      if (row.status === "done") {
        return (row.result_json ?? { ok: true }) as T;
      }
      if (row.status === "failed") {
        throw new Error(row.error || `Command ${kind} failed on daemon`);
      }
    }
    throw new Error(`Command ${kind} queued — machine did not acknowledge within ${Math.round(timeoutMs / 1000)}s`);
  }

  private async withAutoFallback<T>(
    directFn: () => Promise<T>,
    relayFn: () => Promise<T>
  ): Promise<T> {
    if (this.canDirect()) {
      try {
        return await directFn();
      } catch (err) {
        if (!this.canSupabase()) throw err;
        // Demote to cloud relay seamlessly if direct link dropped (e.g., stepped off Wi-Fi).
        this.machine = { ...this.machine, tier: "relay" };
        return relayFn();
      }
    }
    return relayFn();
  }

  // ---- Projects ----

  async listProjects(): Promise<{ projects: ProjectSummary[]; workspace: string }> {
    return this.withAutoFallback(
      () => this.directJson<{ projects: ProjectSummary[]; workspace: string }>("/api/projects"),
      () => this.sendRelayCommand<{ projects: ProjectSummary[]; workspace: string }>("project.list")
    );
  }

  async openProject(path: string): Promise<{ project: string }> {
    this.setProject(path);
    return this.withAutoFallback(
      () => this.directJson<{ project: string }>("/api/projects/open", { method: "POST", body: { path } }),
      () => this.sendRelayCommand<{ project: string }>("project.open", { path })
    );
  }

  // ---- Runs & Steering ----

  async listRuns(): Promise<RunSummary[]> {
    return this.withAutoFallback(
      async () => {
        const res = await this.directJson<{ runs: RunSummary[] }>("/api/runs");
        return res.runs ?? [];
      },
      async () => {
        const base = normalizeBaseUrl(this.machine.supabaseUrl!);
        const res = await this.fetchImpl(
          `${base}/rest/v1/tm_runs?machine_id=eq.${encodeURIComponent(
            this.machine.supabaseMachineId!
          )}&order=updated_at.desc`,
          {
            headers: {
              apikey: this.machine.supabaseAnonKey!,
              Authorization: `Bearer ${this.machine.supabasePhoneToken || this.machine.supabaseAnonKey!}`,
            },
          }
        );
        if (!res.ok) return [];
        const rows = (await res.json()) as Array<{ summary_json?: RunSummary }>;
        return rows.map((r) => r.summary_json).filter((r): r is RunSummary => Boolean(r));
      }
    );
  }

  async getRun(id: string): Promise<RunDetail> {
    return this.withAutoFallback(
      () => this.directJson<RunDetail>(`/api/runs/${encodeURIComponent(id)}`),
      async () => {
        const runs = await this.listRuns();
        const found = runs.find((r) => r.id === id);
        if (!found) throw new Error(`Run ${id} not found`);
        return found;
      }
    );
  }

  async createRun(input: {
    prompt: string;
    yes?: boolean;
    mode?: string;
    permission_mode?: string;
    goal?: string;
  }): Promise<{ id: string }> {
    return this.withAutoFallback(
      () => this.directJson<{ id: string }>("/api/runs", { method: "POST", body: input }),
      () => this.sendRelayCommand<{ id: string }>("run.create", input)
    );
  }

  async approveRun(id: string, note?: string): Promise<void> {
    await this.withAutoFallback(
      () =>
        this.directJson(`/api/runs/${encodeURIComponent(id)}/approve`, {
          method: "POST",
          body: note ? { note } : {},
        }),
      () => this.sendRelayCommand("run.approve", { run_id: id, note })
    );
  }

  async rejectRun(id: string, prompt?: string): Promise<void> {
    await this.withAutoFallback(
      () =>
        this.directJson(`/api/runs/${encodeURIComponent(id)}/reject`, {
          method: "POST",
          body: prompt ? { prompt } : {},
        }),
      () => this.sendRelayCommand("run.reject", { run_id: id, prompt })
    );
  }

  async resumeRun(id: string): Promise<void> {
    await this.withAutoFallback(
      () => this.directJson(`/api/runs/${encodeURIComponent(id)}/resume`, { method: "POST", body: {} }),
      () => this.sendRelayCommand("run.resume", { run_id: id })
    );
  }

  async cancelRun(id: string, mode: "graceful" | "force" = "graceful"): Promise<void> {
    await this.withAutoFallback(
      () =>
        this.directJson(`/api/runs/${encodeURIComponent(id)}/cancel`, {
          method: "POST",
          body: { mode },
        }),
      () => this.sendRelayCommand("run.cancel", { run_id: id, mode })
    );
  }

  async sendNote(id: string, text: string, to = "master"): Promise<void> {
    await this.withAutoFallback(
      () =>
        this.directJson(`/api/runs/${encodeURIComponent(id)}/notes`, {
          method: "POST",
          body: { to, text },
        }),
      () => this.sendRelayCommand("run.note", { run_id: id, to, text })
    );
  }

  async getAgents(id: string, after = 0): Promise<{ next: number; entries: AgentEntry[] }> {
    return this.withAutoFallback(
      () =>
        this.directJson<{ next: number; entries: AgentEntry[] }>(
          `/api/runs/${encodeURIComponent(id)}/agents?after=${after}`
        ),
      async () => ({ next: after, entries: [] })
    );
  }

  // ---- Approvals ----

  async listApprovals(): Promise<ApprovalItem[]> {
    return this.withAutoFallback(
      async () => {
        const res = await this.directJson<{ approvals: ApprovalItem[] }>("/api/approvals");
        return res.approvals ?? [];
      },
      async () => {
        const base = normalizeBaseUrl(this.machine.supabaseUrl!);
        const res = await this.fetchImpl(
          `${base}/rest/v1/tm_interactions?machine_id=eq.${encodeURIComponent(
            this.machine.supabaseMachineId!
          )}&kind=eq.approval`,
          {
            headers: {
              apikey: this.machine.supabaseAnonKey!,
              Authorization: `Bearer ${this.machine.supabasePhoneToken || this.machine.supabaseAnonKey!}`,
            },
          }
        );
        if (!res.ok) return [];
        const rows = (await res.json()) as Array<{ payload_json?: ApprovalItem }>;
        return rows.map((r) => r.payload_json).filter((a): a is ApprovalItem => Boolean(a));
      }
    );
  }

  async decideApproval(approvalId: string, decision: "allow" | "deny"): Promise<void> {
    await this.withAutoFallback(
      () =>
        this.directJson(`/api/approvals/${encodeURIComponent(approvalId)}/${decision}`, {
          method: "POST",
          body: {},
        }),
      () =>
        this.sendRelayCommand("approval.decide", {
          approval_id: approvalId,
          decision,
        })
    );
  }

  // ---- Diffs & Files ----

  async getDiff(runId: string): Promise<{ diff: string }> {
    return this.withAutoFallback(
      () => this.directJson<{ diff: string }>(`/api/runs/${encodeURIComponent(runId)}/diff`),
      () => this.sendRelayCommand<{ diff: string }>("run.diff", { run_id: runId })
    );
  }

  async listFiles(): Promise<string[]> {
    return this.withAutoFallback(
      async () => {
        const res = await this.directJson<{ files: string[] }>("/api/files");
        return res.files ?? [];
      },
      async () => {
        const res = await this.sendRelayCommand<{ files: string[] }>("files.tree");
        return res.files ?? [];
      }
    );
  }

  async readFile(path: string): Promise<{ path: string; content: string }> {
    return this.withAutoFallback(
      () =>
        this.directJson<{ path: string; content: string }>(
          `/api/file?path=${encodeURIComponent(path)}`
        ),
      () => this.sendRelayCommand<{ path: string; content: string }>("files.read", { path })
    );
  }

  // ---- Live Preview ----

  async getPreviewStatus(runId: string): Promise<PreviewStatus> {
    return this.withAutoFallback(
      () => this.directJson<PreviewStatus>(`/api/runs/${encodeURIComponent(runId)}/preview`),
      () => this.sendRelayCommand<PreviewStatus>("preview.status", { run_id: runId })
    );
  }

  async startPreview(runId: string): Promise<PreviewStatus> {
    return this.withAutoFallback(
      () =>
        this.directJson<PreviewStatus>(`/api/runs/${encodeURIComponent(runId)}/preview`, {
          method: "POST",
          body: {},
        }),
      () => this.sendRelayCommand<PreviewStatus>("preview.start", { run_id: runId })
    );
  }

  async stopPreview(runId: string): Promise<void> {
    await this.withAutoFallback(
      () =>
        this.directJson(`/api/runs/${encodeURIComponent(runId)}/preview/stop`, {
          method: "POST",
          body: {},
        }),
      () => this.sendRelayCommand("preview.stop", { run_id: runId })
    );
  }

  previewProxyUrl(runId: string): string | null {
    const base = this.directBase();
    if (!base || !this.machine.token) return null;
    const params = new URLSearchParams({ token: this.machine.token });
    if (this.machine.activeProject) {
      params.set("project", this.machine.activeProject);
    }
    return `${base}/api/runs/${encodeURIComponent(runId)}/preview/proxy?${params.toString()}`;
  }

  // ---- Voice Transcription ----

  async transcribeAudio(
    audioBase64: string,
    mime = "audio/m4a",
    filename = "voice.m4a"
  ): Promise<string> {
    const payload = { audio_base64: audioBase64, mime, filename };
    const res = await this.withAutoFallback(
      () =>
        this.directJson<{ text?: string }>("/api/computer/voice/transcribe", {
          method: "POST",
          body: payload,
        }),
      () => this.sendRelayCommand<{ text?: string }>("voice.transcribe", payload, 25000)
    );
    return (res.text ?? "").trim();
  }

  // ---- Phase 2 Registries ----

  async listAcpAgents(): Promise<AcpAgentInfo[]> {
    const res = await this.withAutoFallback(
      () => this.directJson<{ agents: AcpAgentInfo[] }>("/api/acp/agents"),
      () => this.sendRelayCommand<{ agents: AcpAgentInfo[] }>("acp.agents")
    );
    return res.agents ?? [];
  }

  async listNativeProviders(probeLocal = false): Promise<NativeProviderInfo[]> {
    const res = await this.withAutoFallback(
      () =>
        this.directJson<{ providers: NativeProviderInfo[] }>(
          `/api/native-providers${probeLocal ? "?probe_local=1" : ""}`
        ),
      () =>
        this.sendRelayCommand<{ providers: NativeProviderInfo[] }>("native.providers", {
          probe_local: probeLocal,
        })
    );
    return res.providers ?? [];
  }

  // ---- Issues, Snooze & Documents ----

  async listIssues(): Promise<IssueSummary[]> {
    const res = await this.directJson<{ issues: IssueSummary[] }>("/api/issues");
    return res.issues ?? [];
  }

  async snoozeRun(runId: string, hours: number | null): Promise<void> {
    await this.directJson(`/api/runs/${encodeURIComponent(runId)}/flags`, {
      method: "POST",
      body: hours === null ? { snoozed_until: null } : { snooze_hours: hours },
    });
  }

  async listComputerDocs(): Promise<{ id: string; title: string; kind: string }[]> {
    const res = await this.directJson<{ docs: { id: string; title: string; kind: string }[] }>("/api/computer/docs");
    return res.docs ?? [];
  }

  // ---- Tier 1 SSE / Tier 2 Realtime Streaming ----

  subscribeRunStream(
    runId: string,
    handlers: StreamHandlers,
    cursors?: { after?: number; agentsAfter?: number }
  ): StreamSubscription {
    if (this.canDirect()) {
      return this.openDirectSse(runId, handlers, cursors);
    }
    if (this.canSupabase()) {
      return this.openSupabaseRealtime(runId, handlers);
    }
    return { close: () => undefined };
  }

  private openDirectSse(
    runId: string,
    handlers: StreamHandlers,
    cursors?: { after?: number; agentsAfter?: number }
  ): StreamSubscription {
    const base = this.directBase();
    if (!base || !this.machine.token) return { close: () => undefined };
    const params = new URLSearchParams({
      token: this.machine.token,
      after: String(cursors?.after ?? 0),
      agents_after: String(cursors?.agentsAfter ?? 0),
    });
    if (this.machine.activeProject) {
      params.set("project", this.machine.activeProject);
    }
    const url = `${base}/api/runs/${encodeURIComponent(runId)}/stream?${params.toString()}`;
    const controller = new AbortController();
    let closed = false;

    void (async () => {
      try {
        const res = await this.fetchImpl(url, {
          method: "GET",
          headers: { Accept: "text/event-stream" },
          signal: controller.signal,
        });
        if (!res.ok || !res.body) {
          throw new Error(`SSE stream failed (${res.status})`);
        }
        const reader = res.body.getReader();
        const decoder = new TextDecoder();
        let buffer = "";
        while (!closed) {
          const { done, value } = await reader.read();
          if (done) break;
          buffer += decoder.decode(value, { stream: true });
          const frames = buffer.split("\n\n");
          buffer = frames.pop() ?? "";
          for (const frame of frames) {
            dispatchSseFrame(frame, handlers);
          }
        }
      } catch (err) {
        if (!closed) {
          handlers.onError?.(err instanceof Error ? err : new Error(String(err)));
        }
      }
    })();

    return {
      close: () => {
        closed = true;
        controller.abort();
      },
    };
  }

  private openSupabaseRealtime(runId: string, handlers: StreamHandlers): StreamSubscription {
    const base = normalizeBaseUrl(this.machine.supabaseUrl!);
    const wsUrl = `${base.replace(/^http/i, "ws")}/realtime/v1/websocket?apikey=${encodeURIComponent(
      this.machine.supabaseAnonKey!
    )}&vsn=1.0.0`;
    let ws: WebSocket | null = null;
    let heartbeat: ReturnType<typeof setInterval> | null = null;
    let closed = false;

    try {
      ws = new WebSocket(wsUrl);
      const topic = `realtime:public:tm_runs:machine_id=eq.${this.machine.supabaseMachineId}`;
      ws.onopen = () => {
        if (closed || !ws) return;
        ws.send(
          JSON.stringify({
            topic,
            event: "phx_join",
            payload: {
              config: {
                postgres_changes: [
                  {
                    event: "*",
                    schema: "public",
                    table: "tm_runs",
                    filter: `machine_id=eq.${this.machine.supabaseMachineId}`,
                  },
                ],
              },
            },
            ref: "1",
          })
        );
        heartbeat = setInterval(() => {
          if (ws && ws.readyState === 1) {
            ws.send(JSON.stringify({ topic: "phoenix", event: "heartbeat", payload: {}, ref: "hb" }));
          }
        }, 25_000);
      };
      ws.onmessage = (msg) => {
        try {
          const parsed = JSON.parse(String(msg.data)) as {
            event?: string;
            payload?: { data?: { record?: { run_id?: string; summary_json?: RunSummary } } };
          };
          const rec = parsed.payload?.data?.record;
          if (rec && rec.run_id === runId && rec.summary_json) {
            handlers.onEvent?.(rec.summary_json);
            if (!rec.summary_json.active) {
              handlers.onIdle?.(rec.summary_json.phase);
            }
          }
        } catch {
          // Ignore malformed Phoenix frames.
        }
      };
      ws.onerror = () => {
        if (!closed) {
          handlers.onError?.(new Error("Supabase Realtime WebSocket error"));
        }
      };
    } catch (err) {
      handlers.onError?.(err instanceof Error ? err : new Error(String(err)));
    }

    return {
      close: () => {
        closed = true;
        if (heartbeat) clearInterval(heartbeat);
        try {
          ws?.close();
        } catch {
          // Ignore close errors.
        }
      },
    };
  }
}

export function dispatchSseFrame(frame: string, handlers: StreamHandlers): void {
  let eventName = "message";
  let eventId: string | undefined;
  const dataLines: string[] = [];
  for (const rawLine of frame.split(/\r?\n/)) {
    if (!rawLine || rawLine.startsWith(":")) continue;
    if (rawLine.startsWith("event:")) {
      eventName = rawLine.slice(6).trim();
    } else if (rawLine.startsWith("id:")) {
      eventId = rawLine.slice(3).trim();
    } else if (rawLine.startsWith("data:")) {
      dataLines.push(rawLine.slice(5).trimStart());
    }
  }
  if (dataLines.length === 0) return;
  const rawData = dataLines.join("\n");
  try {
    const parsed = JSON.parse(rawData) as Record<string, unknown>;
    if (eventName === "agent") {
      handlers.onAgent?.(parsed as unknown as AgentEntry);
    } else if (eventName === "idle") {
      handlers.onIdle?.(String(parsed.phase ?? "idle"));
    } else {
      handlers.onEvent?.(parsed, eventId);
    }
  } catch {
    // Ignore non-JSON keepalive frames.
  }
}
