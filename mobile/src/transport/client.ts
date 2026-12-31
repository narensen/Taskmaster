import type {
  AcpAgentInfo,
  AgentEntry,
  ApprovalItem,
  BotAside,
  BotCard,
  BotInbox,
  BotMessageRow,
  BotPage,
  BotSummary,
  ChromeExtensionStatusSummary,
  ComputerScreenSnapshot,
  ComputerSessionSummary,
  ComputerStatusSummary,
  ConnectorStatus,
  DexterStatusSummary,
  BotTask,
  ChatHit,
  IssueSummary,
  MachineProfile,
  MobileRoutineSummary,
  NativeProviderInfo,
  PreviewStatus,
  ProjectSummary,
  RunDetail,
  RunSummary,
  T3CodeStatusSummary,
  T3PromptResult,
  T3ThreadSummary,
  TransportTier,
  VirtualDesktopStatusSummary,
} from "../types";
import {
  applySupabaseSession,
  claimPhonePairing,
  ensureSupabaseSession,
  normalizeBaseUrl,
  probeDirectEndpoint,
  probeMachineTier,
  probeRoad,
  signInSupabasePhone,
  supabaseAuthHeaders,
} from "../store/machineLogic";
import type { AppOffer, PageOffer } from "../updateLogic";
import { isRoad, roadBase, roadWay, type RoadWay } from "./road";

class DaemonError extends Error {
  status?: number;
}
/** How long after a failed or lost direct road it is tried again. */
const RETRY_DIRECT_MS = 20_000;

export interface StreamHandlers {
  onEvent?: (event: unknown, id?: string) => void;
  onAgent?: (entry: AgentEntry) => void;
  onIdle?: (phase: string) => void;
  onError?: (err: Error) => void;
}

type StreamFetch = (url: string, init: { headers: Record<string, string>; signal: AbortSignal }) =>
  Promise<Pick<Response, "ok" | "status" | "body">>;

export interface StreamSubscription {
  close: () => void;
}

export interface ClientTransportMeta {
  tier: TransportTier;
  endpoint?: string;
  latencyMs?: number;
}

function normalizeVirtualDesktop(
  value: Partial<VirtualDesktopStatusSummary> | null | undefined
): VirtualDesktopStatusSummary {
  return {
    available: value?.available === true,
    xvfb_installed: value?.xvfb_installed === true,
    wm: value?.wm ?? null,
    running: value?.running === true,
    display: value?.display ?? null,
    width: typeof value?.width === "number" && Number.isFinite(value.width) ? value.width : 0,
    height: typeof value?.height === "number" && Number.isFinite(value.height) ? value.height : 0,
    install_hint: value?.install_hint ?? null,
  };
}

function normalizeComputerStatus(
  raw: Partial<ComputerStatusSummary> | null | undefined,
  extension?: ChromeExtensionStatusSummary | null
): ComputerStatusSummary {
  const caps = raw ?? {};
  const ext = extension ?? caps.chrome_extension ?? null;
  return {
    ...caps,
    enabled: caps.enabled === true,
    bot_desktop: caps.bot_desktop ?? (caps.enabled === true),
    mode: caps.mode ?? "host",
    display_scale:
      typeof caps.display_scale === "number" && Number.isFinite(caps.display_scale)
        ? caps.display_scale
        : 1,
    virtual_desktop: normalizeVirtualDesktop(caps.virtual_desktop),
    display: caps.display ?? null,
    wayland: caps.wayland ?? null,
    wayland_remote_connected: caps.wayland_remote_connected === true,
    screenshot_backend: caps.screenshot_backend ?? null,
    pointer_backend: caps.pointer_backend ?? null,
    keyboard_backend: caps.keyboard_backend ?? null,
    window_backend: caps.window_backend ?? null,
    clipboard_backend: caps.clipboard_backend ?? null,
    install_hint: caps.install_hint ?? null,
    chrome_extension: ext,
    chrome_extension_connected:
      ext?.connected ?? caps.chrome_extension_connected ?? false,
    chrome_extension_paused: ext?.paused ?? caps.chrome_extension_paused ?? false,
    chrome_extension_tabs: ext?.tab_count ?? caps.chrome_extension_tabs ?? 0,
    dexter: caps.dexter ?? null,
  };
}

/**
 * 3-tier smart auto-connect client for Taskmaster daemons:
 * - Tier 1 (Direct): LAN, Tailscale or the phone's own road (`road.ts`), direct HTTP + incremental SSE with `X-Taskmaster-Project`
 * - Tier 2 (Supabase Realtime): Live Phoenix WebSocket updates when away from LAN/Tailscale
 * - Tier 3 (Supabase Durable Queue): `tm_commands` request/response queue with automatic project scoping
 */
export class TaskmasterClient {
  private machine: MachineProfile;
  private fetchImpl: typeof fetch;
  private onProfile?: (machine: MachineProfile) => void;
  private sessionDetailCache = new Map<string, { key: string; detail: ComputerSessionSummary }>();

  private fetchStream: StreamFetch;

  constructor(
    machine: MachineProfile,
    fetchImpl: typeof fetch = fetch,
    fetchStream: StreamFetch = fetchImpl,
    onProfile?: (machine: MachineProfile) => void
  ) {
    this.fetchStream = fetchStream;
    this.machine = { ...machine };
    this.onProfile = onProfile;
    this.fetchImpl = async (url, init) => {
      // Streams and host probes already own their abort signals.
      if (init?.signal) return fetchImpl(url, init);
      const controller = new AbortController();
      const timer = setTimeout(() => controller.abort(), init?.method && init.method !== "GET" ? 60000 : 15000);
      try {
        return await fetchImpl(url, { ...init, signal: controller.signal });
      } catch (err) {
        if (!controller.signal.aborted) throw err;
        throw new DaemonError("The request timed out. Refresh to check the result.");
      } finally {
        clearTimeout(timer);
      }
    };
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

  updateProfile(machine: MachineProfile): void {
    this.machine = { ...machine };
  }

  async refreshTier(): Promise<MachineProfile> {
    await this.refreshSupabaseIfNeeded();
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

  /**
   * Sign in with the Cloud Relay link's email and password, claim the one-time code,
   * and keep only the resulting session. The password is not stored.
   */
  async pairSupabasePhone(input: {
    email: string;
    password: string;
    code?: string;
    label?: string;
  }): Promise<MachineProfile> {
    if (!this.machine.supabaseUrl || !this.machine.supabaseAnonKey || !this.machine.supabaseMachineId) {
      throw new Error("Supabase Cloud Relay is not configured for this machine.");
    }
    const code = input.code?.trim() ?? "";
    if (!code) {
      throw new Error("This pairing link has no one-time code, so the phone cannot claim access.");
    }
    const session = await signInSupabasePhone(
      {
        supabaseUrl: this.machine.supabaseUrl,
        anonKey: this.machine.supabaseAnonKey,
        email: input.email,
        password: input.password,
      },
      this.fetchImpl
    );
    try {
      await claimPhonePairing(
        {
          supabaseUrl: this.machine.supabaseUrl,
          anonKey: this.machine.supabaseAnonKey,
          accessToken: session.accessToken,
          machineId: this.machine.supabaseMachineId,
          code,
          label: input.label ?? "Taskmaster Mobile",
        },
        this.fetchImpl
      );
    } catch (err) {
      throw err instanceof Error ? err : new Error("Could not claim the phone pairing.");
    }
    this.machine = applySupabaseSession(this.machine, session);
    this.onProfile?.(this.machine);
    return this.machine;
  }

  private async refreshSupabaseIfNeeded(): Promise<void> {
    const next = await ensureSupabaseSession(this.machine, this.fetchImpl);
    if (
      next.supabasePhoneToken === this.machine.supabasePhoneToken &&
      next.supabaseRefreshToken === this.machine.supabaseRefreshToken &&
      next.supabaseTokenExpiresAt === this.machine.supabaseTokenExpiresAt
    ) {
      return;
    }
    this.machine = next;
    this.onProfile?.(this.machine);
  }

  /** Exchange a one-time pairing code for a device bearer token (`POST /api/pair`). */
  async pairWithCode(code: string, label = "Taskmaster Mobile"): Promise<string> {
    // The first request over the phone's own road also finds the way, so it gets a moment.
    const own = this.machine.road && !this.machine.directUrl && !this.machine.tailscaleUrl ? await probeRoad(this.machine.road, 20000, this.fetchImpl) : null;
    const base = own ? roadBase(own.endpoint) : this.directBase();
    if (!base) {
      throw new Error("The computer could not be reached. Check that it is on, then try again.");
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
      activeEndpoint: own?.endpoint ?? base,
      online: true,
    };
    return data.token;
  }

  private directBase(): string | undefined {
    if (this.machine.tier === "direct" && this.machine.activeEndpoint) {
      if (isRoad(this.machine.activeEndpoint)) return roadBase(this.machine.activeEndpoint);
      return normalizeBaseUrl(this.machine.activeEndpoint);
    }
    const raw = this.machine.directUrl || this.machine.tailscaleUrl;
    return raw ? normalizeBaseUrl(raw) : undefined;
  }

  /** What the computer has on offer for this app, and where to fetch it. Only over a direct road: the cloud never carries an app. */
  async appOffer(): Promise<{ base: string; token: string; page?: PageOffer; app?: AppOffer } | null> {
    const base = this.directBase();
    if (!this.canDirect() || !base) return null;
    return { ...(await this.directJson<{ page?: PageOffer; app?: AppOffer }>("/api/phone/app")), base, token: this.machine.token! };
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
    init?: { method?: "GET" | "POST" | "PATCH" | "DELETE"; body?: unknown }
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
      if (res.ok) throw new DaemonError("The host returned an unreadable response.");
      parsed = { error: text };
    }
    if (!res.ok) {
      throw Object.assign(new DaemonError(String(parsed.error || `Request failed (${res.status})`)), { status: res.status });
    }
    return parsed as T;
  }

  /** Coding threads. What is in a person's code goes only over the direct road, never through the cloud. */
  async code<T>(method: "GET" | "POST" | "PATCH" | "DELETE", path: string, body?: unknown): Promise<T> {
    if (!/^\/api\/code(?:[/?]|$)/.test(path) || /(?:^|\/|%2f)(?:\.|%2e){1,2}(?:\/|%2f|\?|$)/i.test(path) || !["GET", "POST", "PATCH", "DELETE"].includes(method)) throw new Error("Unsupported action");
    if (!this.canDirect()) {
      await this.reachRoad();
      if (!this.canDirect()) this.findDirect();
    }
    if (!this.canDirect()) throw new Error("Code needs the direct connection to your computer. Open Devices on the computer and pair this phone again.");
    try {
      return await this.directJson<T>(path, { method, body });
    } catch (err) {
      if (!(err instanceof DaemonError) && this.canSupabase()) this.leaveDirect();
      throw err;
    }
  }

  startT3Login(origin: string) {
    return this.sendRelayCommand<{ authorize_url: string }>("t3_code.auth.start", { origin }, 30000);
  }

  finishT3Login(reply: { state: string; code: string; iss: string | null }) {
    return this.sendRelayCommand<{ connected: boolean }>("t3_code.auth.finish", reply, 45000);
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
    await this.refreshSupabaseIfNeeded();
    const base = normalizeBaseUrl(this.machine.supabaseUrl!);
    const headers = supabaseAuthHeaders(
      this.machine.supabaseAnonKey!,
      this.machine.supabasePhoneToken,
      {
        "Content-Type": "application/json",
        Prefer: "return=representation",
      }
    );
    const scopedPayload =
      this.machine.activeProject && !payload.project && kind !== "project.open" && kind !== "voice.duplex" && kind !== "voice.prepare"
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
    // One outstanding command × one GET per tick with exponential backoff.
    const signIn = kind === "t3_code.status" || kind === "t3_code.auth.start" || kind === "t3_code.auth.finish";
    const backoffSteps = [450, 900, 1500, 2000];
    let step = 0;
    let interval = 450;
    while (Date.now() < deadline) {
      const remaining = deadline - Date.now();
      if (remaining <= 0) break;
      const waitMs = signIn
        ? Math.min(interval, remaining)
        : Math.min(backoffSteps[Math.min(step, backoffSteps.length - 1)]!, remaining);
      await new Promise((r) => setTimeout(r, waitMs));
      if (signIn) interval = Math.min(2000, interval * 2);
      else step += 1;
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

  private nextProbe = 0;

  /** The direct road has gone, as when the phone leaves the Wi-Fi. The cloud takes over until it is back. */
  private leaveDirect() {
    this.machine = { ...this.machine, tier: "relay" };
    this.nextProbe = Date.now() + RETRY_DIRECT_MS;
  }

  /** Looks whether the direct road is open again. Only when something is asked, and at most once in 20 s. */
  private findDirect() {
    const urls = [this.machine.directUrl, this.machine.tailscaleUrl].filter((u): u is string => Boolean(u?.trim()));
    if (!this.machine.token || !(urls.length || this.machine.road) || Date.now() < this.nextProbe) return;
    this.nextProbe = Date.now() + RETRY_DIRECT_MS;
    for (const url of urls) void probeDirectEndpoint(url, 1800, this.fetchImpl).then((found) => this.takeDirect(found));
    if (this.machine.road) void probeRoad(this.machine.road, undefined, this.fetchImpl).then((found) => this.takeDirect(found));
  }

  private takeDirect(found: { endpoint: string; latencyMs: number } | null) {
    if (!found || this.canDirect()) return;
    this.machine = { ...this.machine, tier: "direct", activeEndpoint: found.endpoint, latencyMs: found.latencyMs, online: true };
  }

  private reaching: Promise<void> | null = null;

  /** With no cloud beside it, the phone's own road is worth waiting for. All requests wait for the same look. */
  private async reachRoad() {
    if (!this.machine.road || !this.machine.token) return;
    this.reaching ??= probeRoad(this.machine.road, undefined, this.fetchImpl)
      .then((found) => this.takeDirect(found))
      .finally(() => { this.reaching = null; });
    await this.reaching;
  }

  /** The bots and their work, over the best road there is. `route` says which one that was. */
  async workspace(): Promise<Awaited<ReturnType<TaskmasterClient["cloudWorkspace"]>> & { route: "direct" | "cloud"; way?: RoadWay }> {
    return this.withAutoFallback<Awaited<ReturnType<TaskmasterClient["cloudWorkspace"]>> & { route: "direct" | "cloud"; way?: RoadWay }>(
      async () => {
        const [bots, sessions] = await Promise.all([this.listBots(), this.listComputerSessions()]);
        // One of them went over the cloud, so the cloud must say how fresh all of it is.
        if (!this.canDirect()) throw new Error("The direct connection was lost.");
        const now = Date.now();
        return { name: this.machine.name, project: "", online: true, current: true, sessions, bots, seen: now, synced: now, route: "direct", way: await roadWay(this.machine.activeEndpoint) };
      },
      async () => ({ ...(await this.cloudWorkspace()), route: "cloud" })
    );
  }

  private async withAutoFallback<T>(
    directFn: () => Promise<T>,
    relayFn: () => Promise<T>,
    singleAttempt = false
  ): Promise<T> {
    if (!this.canDirect() && !this.canSupabase()) await this.reachRoad();
    if (this.canDirect()) {
      try {
        return await directFn();
      } catch (err) {
        if (!this.canSupabase()) throw err;
        // A refused token never ran anything, so the cloud can take over even for what is sent once.
        const refused = err instanceof DaemonError && err.status === 401;
        if (err instanceof DaemonError && !refused) throw err;
        this.leaveDirect();
        if (singleAttempt && !refused) throw err;
        return relayFn();
      }
    }
    this.findDirect();
    if (!this.canSupabase()) {
      throw new Error("No connection. Check the host in Devices or pair it again.");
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

  /** Loads the computer's ears and voice, so the first sentence does not wait for them. */
  async warmVoice(): Promise<void> {
    if (this.canDirect()) await this.directJson("/api/voice/warm", { method: "POST" });
  }

  async prepareVoice() {
    return this.withAutoFallback(
      () => this.directJson("/api/voice/prepare", {method: "POST"}),
      () => this.sendRelayCommand("voice.prepare", {at: Math.floor(Date.now() / 1000)})
    );
  }

  async cloudVoiceOffer(publicKey: string) {
    const base = normalizeBaseUrl(this.machine.supabaseUrl || "");
    const key = this.machine.supabaseAnonKey;
    if (!/^https:\/\/[a-z0-9.-]+(:\d+)?$/i.test(base) || !key) throw Error("Pair Cloud relay first.");
    const answer = await this.sendRelayCommand<{ topic: string; publicKey: string }>("voice.duplex", { publicKey }, 30000);
    const endpoint = base.replace(/^https:/i, "wss:") + "/realtime/v1/websocket?apikey=" + encodeURIComponent(key) + "&vsn=1.0.0";
    return { ...answer, endpoint };
  }

  duplexEndpoint() {
    const base = this.directBase();
    if (!this.canDirect() || !base) throw new Error("Pair directly with your computer to use PersonaPlex.");
    if (!/^https:\/\//i.test(base) && !/^http:\/\/(localhost|127\.0\.0\.1)(:\d+)?$/i.test(base)) {
      throw new Error("Use a direct HTTPS connection or a USB loopback connection for voice audio.");
    }
    return { url: base + "/api/voice/duplex", authorization: "Bearer " + this.machine.token };
  }

  async conversation(text: string, context: string) {
    const body = { text, context };
    type Reply = { answer: string; model: string };
    return this.withAutoFallback(
      () => this.directJson<Reply>("/api/voice/conversation", { method: "POST", body }),
      () => this.sendRelayCommand<Reply>("voice.conversation", body, 65000)
    );
  }

  async phonePush(body: Record<string, unknown>) {
    return this.withAutoFallback(
      () => this.directJson<{ key?: string }>("/api/push/phone", { method: "POST", body }),
      () => this.sendRelayCommand<{ key?: string }>("push.phone", body, 30000)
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
        const query = new URLSearchParams({
          machine_id: `eq.${this.machine.supabaseMachineId!}`,
          order: "updated_at.desc",
        });
        const project = this.machine.activeProject?.split(/[/\\]/).filter(Boolean).pop();
        if (project) query.set("project", `eq.${project}`);
        const res = await this.fetchImpl(`${base}/rest/v1/tm_runs?${query}`, {
          headers: await this.supabaseRestHeaders(),
        });
        if (!res.ok) throw new Error(`Could not load runs (${res.status}).`);
        const rows = (await res.json()) as Array<{ summary_json?: RunSummary }>;
        return rows.map((r) => r.summary_json).filter((r): r is RunSummary => Boolean(r));
      }
    );
  }

  async getRun(id: string): Promise<RunDetail> {
    return this.withAutoFallback(
      () => this.directJson<RunDetail>(`/api/runs/${encodeURIComponent(id)}`),
      async () => {
        const base = normalizeBaseUrl(this.machine.supabaseUrl!);
        const query = new URLSearchParams({
          machine_id: `eq.${this.machine.supabaseMachineId}`, run_id: `eq.${id}`, select: "detail_json",
        });
        const project = this.machine.activeProject?.split(/[\/]/).filter(Boolean).pop();
        if (project) query.set("project", `eq.${project}`);
        const res = await this.fetchImpl(`${base}/rest/v1/tm_runs?${query}`, {
          headers: await this.supabaseRestHeaders(),
        });
        if (!res.ok) throw new Error("Couldn’t load run details. Try again.");
        const rows = (await res.json()) as { detail_json?: RunDetail }[];
        const detail = rows[0]?.detail_json;
        if (!detail || detail.id !== id) throw new Error("Run details haven’t synced. Reconnect to the host.");
        return detail;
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

  async switchProvider(id: string, role: string, provider: string): Promise<void> {
    const body = { roles: { [role]: provider }, models: { [role]: "" } };
    await this.withAutoFallback(
      () => this.directJson(`/api/runs/${encodeURIComponent(id)}/roles`, { method: "POST", body }),
      () => this.sendRelayCommand("run.switch_roles", { run_id: id, ...body })
    );
  }

  async resumeRun(id: string, options: { override_budget?: boolean } = {}): Promise<void> {
    await this.withAutoFallback(
      () => this.directJson(`/api/runs/${encodeURIComponent(id)}/resume`, { method: "POST", body: options }),
      // Relay resumes the active guard on the host without a request body.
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

  async getAgents(id: string, after?: number): Promise<{ next: number; entries: AgentEntry[] }> {
    if (!this.canDirect()) throw new Error("Connect directly to your computer to read the transcript.");
    const query = after === undefined ? "window=recent" : `after=${after}&stub=1`;
    return this.directJson(`/api/runs/${encodeURIComponent(id)}/agents?${query}`);
  }

  async agentEntry(id: string, index: number): Promise<AgentEntry> {
    const res = await this.directJson<{ entry: AgentEntry }>(
      `/api/runs/${encodeURIComponent(id)}/agents/${index}`
    );
    return res.entry;
  }

  async botProviders() {
    type Catalog = { providers: import("../types").BotProvider[] };
    const result = await this.withAutoFallback(
      () => this.directJson<Catalog>("/api/providers"),
      () => this.sendRelayCommand<Catalog>("computer.providers", {}, 30000)
    );
    return result.providers.filter(p => p.installed);
  }

  async installedProviders() {
    const res = await this.directJson<{ providers: { id: string; name: string; installed: boolean }[] }>(
      "/api/providers"
    );
    return res.providers.filter((p) => p.installed);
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
            headers: await this.supabaseRestHeaders(),
          }
        );
        if (!res.ok) throw new Error(`Could not load approvals (${res.status}).`);
        const rows = (await res.json()) as Array<{ payload_json?: ApprovalItem & { project?: string; project_name?: string } }>;
        const activeProj = this.machine.activeProject?.trim();
        const activeBase = activeProj?.split(/[/\\]/).filter(Boolean).pop();
        return rows
          .map((r) => r.payload_json)
          .filter((a): a is ApprovalItem & { project?: string; project_name?: string } => {
            if (!a) return false;
            if (!activeProj) return true;
            if (a.project) return a.project === activeProj || a.project === activeBase;
            if (a.project_name) return a.project_name === activeBase;
            return true;
          });
      }
    );
  }

  async decideApproval(approvalId: string, decision: "allow" | "deny"): Promise<void> {
    const mapped = decision === "allow" ? "approve" : "deny";
    await this.withAutoFallback(
      () =>
        this.directJson(`/api/approvals/${encodeURIComponent(approvalId)}/${mapped}`, {
          method: "POST",
          body: {},
        }),
      () =>
        this.sendRelayCommand("approval.decide", {
          approval_id: approvalId,
          decision: mapped,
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

  // ---- Bot Sessions & Voice Sync (Voice Plan Phase 2) ----

  private async supabaseRestHeaders(): Promise<Record<string, string>> {
    await this.refreshSupabaseIfNeeded();
    return supabaseAuthHeaders(this.machine.supabaseAnonKey!, this.machine.supabasePhoneToken);
  }

  /**
   * Read the heartbeat, sessions and bot roster in one PostgREST request.
   * One open page × one poll every 12 s. Only the `bots` key of the roster
   * snapshot is selected, so cards, pages and tasks stay on the server.
   */
  async cloudWorkspace() {
    const machine = this.machine.supabaseMachineId;
    if (!machine || !this.machine.supabaseUrl) throw new Error("Pair this browser first.");
    const query = new URLSearchParams({
      id: "eq." + machine,
      select: "name,project,online,last_seen_at,tm_computer_state(updated_at,sessions_json),tm_cloud_state(namespace,updated_at,bots:state_json->bots)",
      "tm_cloud_state.namespace": "eq.bots",
    });
    const response = await this.fetchImpl(
      normalizeBaseUrl(this.machine.supabaseUrl) + "/rest/v1/tm_machines?" + query,
      { headers: await this.supabaseRestHeaders() }
    );
    if (!response.ok) throw new Error("Could not sync this computer. Check Cloud relay in Devices.");
    type Computer = { updated_at: string; sessions_json: ComputerSessionSummary[] };
    const [row] = await response.json() as Array<{
      name: string; project: string; online: boolean; last_seen_at: string;
      tm_computer_state: Computer | Computer[] | null;
      tm_cloud_state: { updated_at: string; bots?: BotSummary[] | null }[] | null;
    }>;
    if (!row) throw new Error("Access was revoked. Pair again from Devices.");
    const state = Array.isArray(row.tm_computer_state) ? row.tm_computer_state[0] : row.tm_computer_state;
    const directory = row.tm_cloud_state?.[0];
    // The heartbeat row is written first. A later table can fail to sync, so the
    // data is only as fresh as its oldest synced part. A namespace that does not
    // exist yet (older daemon) is left out rather than reported as "never".
    const stamps = [row.last_seen_at, state?.updated_at, directory?.updated_at]
      .map((value) => Date.parse(value || ""))
      .filter(Number.isFinite);
    const synced = stamps.length ? Math.min(...stamps) : NaN;
    const seen = Date.parse(row.last_seen_at);
    return {
      name: row.name,
      project: row.project,
      seen: Number.isFinite(seen) ? seen : null,
      synced: Number.isFinite(synced) ? synced : null,
      online: row.online && Date.now() - seen < 90000,
      current: Number.isFinite(synced) && Date.now() - synced < 90000,
      sessions: state?.sessions_json ?? [],
      bots: directory?.bots ?? [],
    };
  }

  async listBots(): Promise<BotSummary[]> {
    type Directory = { bots?: BotSummary[]; connectors?: ConnectorStatus[] };
    const directory = await this.withAutoFallback<Directory>(
      async () => {
        return this.directJson<Directory>("/api/bots?connectors=1");
      },
      async () => {
        const base = normalizeBaseUrl(this.machine.supabaseUrl!);
        const res = await this.fetchImpl(
          `${base}/rest/v1/tm_cloud_state?machine_id=eq.${encodeURIComponent(
            this.machine.supabaseMachineId!
          )}&namespace=eq.bots&select=state_json`,
          { headers: await this.supabaseRestHeaders() }
        );
        if (!res.ok) throw new Error(`Could not load bots (${res.status}).`);
        const rows = (await res.json()) as Array<{ state_json?: Directory }>;
        return rows[0]?.state_json ?? {};
      }
    );
    // Each six-second refresh indexes the snapshot once. Only granted names reach the view.
    const statuses = new Map((directory.connectors ?? []).map(({ name, health }) => [name.toLowerCase(), { name, health }]));
    const all = Array.from(statuses.values());
    return (directory.bots ?? []).map(bot => {
      const grants = bot.custom_mcps ?? [];
      return { ...bot, connectors: grants.includes("*") ? all : grants.map(name =>
        statuses.get(name.toLowerCase()) ?? { name, health: "not available" }) };
    });
  }

  async converseBot(prompt: string): Promise<{
    ok: boolean;
    bot: BotSummary;
    card?: BotCard | null;
    session?: ComputerSessionSummary | null;
  }> {
    return this.withAutoFallback(
      () => this.directJson("/api/bots/converse", { method: "POST", body: { prompt } }),
      () => this.sendRelayCommand("bot.converse", { prompt })
    );
  }

  private t3Probe?: Promise<T3CodeStatusSummary>;
  getT3CodeStatus(): Promise<T3CodeStatusSummary> {
    return this.t3Probe ??= this.probeT3().finally(() => { this.t3Probe = undefined; });
  }

  private async probeT3(): Promise<T3CodeStatusSummary> {
    return this.withAutoFallback(
      async () => {
        const res = await this.directJson<{ t3_code?: T3CodeStatusSummary }>("/api/t3-code/status");
        return res.t3_code ?? {
          installed: false,
          mcp_reachable: false,
          configured: false,
          endpoint: "http://127.0.0.1:3773/mcp",
          projects: [],
        };
      },
      async () => {
        const res = await this.sendRelayCommand<{ t3_code?: T3CodeStatusSummary }>("t3_code.status", {});
        return res.t3_code ?? {
          installed: false,
          mcp_reachable: false,
          configured: false,
          endpoint: "http://127.0.0.1:3773/mcp",
          projects: [],
        };
      }
    );
  }

  async listT3Threads(opts?: {
    query?: string;
    project_path?: string;
    limit?: number;
    environment_id?: string;
  }): Promise<T3ThreadSummary[]> {
    const qs = new URLSearchParams();
    if (opts?.query) qs.set("query", opts.query);
    if (opts?.project_path) qs.set("project_path", opts.project_path);
    if (opts?.limit) qs.set("limit", String(opts.limit));
    if (opts?.environment_id) qs.set("environment_id", opts.environment_id);
    const suffix = qs.toString() ? `?${qs.toString()}` : "";
    const res = await this.withAutoFallback(
      () => this.directJson<{ threads?: T3ThreadSummary[] }>(`/api/t3-code/threads${suffix}`),
      () => this.sendRelayCommand<{ threads?: T3ThreadSummary[] }>("t3_code.threads", opts ?? {})
    );
    return res.threads ?? [];
  }

  async promptT3Code(req: {
    goal: string;
    thread_id?: string;
    send_mode?: "auto" | "queue" | "steer" | "restart";
    project_path?: string;
    context?: string;
    files?: string[];
    environment_id?: string;
  }): Promise<T3PromptResult> {
    // A dropped response can follow a successful launch. Choose a transport
    // once so a lost acknowledgement never queues a second coding task.
    if (!this.canDirect()) return this.sendRelayCommand<T3PromptResult>("t3_code.prompt", req);
    try {
      return await this.directJson<T3PromptResult>("/api/t3-code/prompt", { method: "POST", body: req });
    } catch (error) {
      if (error instanceof DaemonError) throw error;
      throw new Error("Delivery unconfirmed. Check the T3 Code thread before sending again.");
    }
  }

  async getDexterStatus(): Promise<DexterStatusSummary | null> {
    try {
      return await this.withAutoFallback(
        async () => {
          const res = await this.directJson<{ dexter?: DexterStatusSummary }>("/api/dexter/status");
          return res.dexter ?? null;
        },
        async () => {
          const res = await this.sendRelayCommand<{ dexter?: DexterStatusSummary }>("dexter.status", {});
          return res.dexter ?? null;
        }
      );
    } catch {
      return null;
    }
  }

  async startDexter(): Promise<DexterStatusSummary | null> {
    return this.withAutoFallback(
      async () => {
        const res = await this.directJson<{ dexter?: DexterStatusSummary }>("/api/dexter/start", {
          method: "POST",
          body: {},
        });
        return res.dexter ?? null;
      },
      async () => {
        const res = await this.sendRelayCommand<{ dexter?: DexterStatusSummary }>("dexter.start", {}, 45000);
        return res.dexter ?? null;
      }
    );
  }

  async stopDexter(): Promise<DexterStatusSummary | null> {
    return this.withAutoFallback(
      async () => {
        const res = await this.directJson<{ dexter?: DexterStatusSummary }>("/api/dexter/stop", {
          method: "POST",
          body: {},
        });
        return res.dexter ?? null;
      },
      async () => {
        const res = await this.sendRelayCommand<{ dexter?: DexterStatusSummary }>("dexter.stop", {});
        return res.dexter ?? null;
      }
    );
  }

  async typeDuringHandoff(session_id: string, handoff_id: string, click_id: string, text: string): Promise<void> {
    if (!this.canDirect()) throw Error("Typing requires a direct connection.");
    const body = { action: "phone_control", control: "type", text, session_id, handoff_id, click_id,
      x: 0, y: 0, sent_ms: Date.now() };
    await this.directJson("/api/computer/act", { method: "POST", body });
  }

  async requestDesktopControl(session_id: string, pending: boolean): Promise<void> {
    return this.phoneInput({ action: "phone_takeover", session_id, pending, sent_ms: Date.now() });
  }

  async clickDuringHandoff(session_id: string, handoff_id: string, click_id: string, x: number, y: number, control?: string): Promise<void> {
    return this.phoneInput({ action: control ? "phone_control" : "phone_click", control, session_id, handoff_id, click_id, x, y, sent_ms: Date.now() });
  }

  private async phoneInput(body: Record<string, unknown>): Promise<void> {
    // Never retry a click over another transport after an ambiguous response.
    if (this.canDirect()) {
      await this.directJson("/api/computer/act", { method: "POST", body });
    } else {
      await this.sendRelayCommand("computer.act", body, 10000);
    }
  }

  async runDexterAction(instruction: string): Promise<{ ok?: boolean; result?: string }> {
    const payload = { action: "dexter", instruction };
    return this.withAutoFallback(
      () => this.directJson<{ ok?: boolean; result?: string }>("/api/computer/act", { method: "POST", body: payload }),
      () => this.sendRelayCommand<{ ok?: boolean; result?: string }>("computer.act", payload, 45000)
    );
  }

  async getComputerSettings(): Promise<{ voice_wake_word?: string; voice_send_enabled?: boolean }> {
    return this.withAutoFallback(
      async () => {
        const res = await this.directJson<{ settings?: { voice_wake_word?: string; voice_send_enabled?: boolean } }>("/api/computer/settings");
        return res.settings ?? {};
      },
      async () => {
        const base = normalizeBaseUrl(this.machine.supabaseUrl!);
        const id = encodeURIComponent(this.machine.supabaseMachineId!);
        const res = await this.fetchImpl(
          `${base}/rest/v1/tm_cloud_state?machine_id=eq.${id}&namespace=eq.computer_settings&select=state_json`,
          { headers: await this.supabaseRestHeaders() }
        );
        if (!res.ok) return {};
        const rows = (await res.json()) as Array<{ state_json?: { settings?: { voice_wake_word?: string; voice_send_enabled?: boolean } } }>;
        return rows[0]?.state_json?.settings ?? {};
      }
    );
  }

  async listRoutines(botId?: string): Promise<MobileRoutineSummary[]> {
    const raw = await this.withAutoFallback<Array<Record<string, unknown>>>(
      async () => {
        const res = await this.directJson<{ routines?: Array<Record<string, unknown>> }>("/api/computer/routines");
        return res.routines ?? [];
      },
      async () => {
        const base = normalizeBaseUrl(this.machine.supabaseUrl!);
        const id = encodeURIComponent(this.machine.supabaseMachineId!);
        const res = await this.fetchImpl(
          `${base}/rest/v1/tm_cloud_state?machine_id=eq.${id}&namespace=eq.routines&select=state_json`,
          { headers: await this.supabaseRestHeaders() }
        );
        if (!res.ok) throw new Error(`Could not load routines (${res.status}).`);
        const rows = (await res.json()) as Array<{ state_json?: { computer?: { routines?: Array<Record<string, unknown>> } } }>;
        return rows[0]?.state_json?.computer?.routines ?? [];
      }
    );
    // Keep private feed URLs, local paths and webhook tokens out of phone state even on older hosts.
    const summaries: MobileRoutineSummary[] = raw.map((r) => {
      const watch = r.watch as Record<string, unknown> | undefined;
      const ws = r.watch_summary as MobileRoutineSummary["watch_summary"] | undefined;
      const watchSummary = ws ?? (watch ? {
        source_count: Array.isArray(watch.sources) ? watch.sources.length : 0,
        output: typeof watch.output === "string" ? watch.output : "draft",
        digest_times: Array.isArray(watch.digest_times) ? watch.digest_times.map(String) : [],
        quiet_hours: typeof watch.quiet_hours === "string" ? watch.quiet_hours : null,
        paused: Boolean((watch.backoff as Record<string, unknown> | undefined)?.paused_reason),
      } : null);
      return {
        id: String(r.id ?? ""),
        name: String(r.name ?? ""),
        kind: String(r.kind ?? "cron"),
        schedule: String(r.schedule ?? ""),
        bot_id: typeof r.bot_id === "string" ? r.bot_id : null,
        enabled: Boolean(r.enabled),
        run_count: Number(r.run_count ?? 0),
        last_run_at: typeof r.last_run_at === "string" ? r.last_run_at : null,
        last_status: typeof r.last_status === "string" ? r.last_status : null,
        next_run_at: typeof r.next_run_at === "string" ? r.next_run_at : null,
        watch_summary: watchSummary,
      };
    });
    if (!botId) return summaries;
    return summaries.filter((r) => (r.bot_id || "taskmaster-pa") === botId);
  }

  async toggleRoutine(routineId: string, enabled: boolean): Promise<{ ok?: boolean }> {
    return this.withAutoFallback(
      () => this.directJson(`/api/computer/routines/${encodeURIComponent(routineId)}/toggle`, {
        method: "POST",
        body: { enabled },
      }),
      () => this.sendRelayCommand("watch.pause", { routine_id: routineId, enabled })
    );
  }

  async runRoutine(routineId: string): Promise<{ session_id?: string | null }> {
    return this.withAutoFallback(
      () => this.directJson(`/api/computer/routines/${encodeURIComponent(routineId)}/run`, {
        method: "POST",
        body: {},
      }),
      () => this.sendRelayCommand("routine.run", { routine_id: routineId })
    );
  }

  /** Work a bot does by itself from now on. `schedule` is a cron line in the computer's time. */
  async createRoutine(body: { bot_id: string; name: string; schedule: string; prompt: string }): Promise<{ next_run_at?: string | null }> {
    const payload = { ...body, kind: "cron" };
    type Made = { routine?: { next_run_at?: string | null } };
    const made = await this.withAutoFallback(
      () => this.directJson<Made>("/api/computer/routines", { method: "POST", body: payload }),
      () => this.sendRelayCommand<Made>("routine.upsert", payload),
      true
    );
    return { next_run_at: made.routine?.next_run_at ?? null };
  }

  async createFeedWatch(body: {
    bot_id: string;
    name: string;
    schedule: string;
    prompt: string;
    urls: string[];
    output?: "draft" | "summary" | "page";
  }): Promise<{ ok?: boolean }> {
    const payload = {
      name: body.name,
      kind: "feed",
      bot_id: body.bot_id,
      schedule: body.schedule,
      prompt: body.prompt,
      watch: {
        sources: body.urls.map((url) => ({ kind: "rss", url })),
        output: body.output ?? "draft",
      },
    };
    return this.withAutoFallback(
      () => this.directJson("/api/computer/routines", { method: "POST", body: payload }),
      () => this.sendRelayCommand("routine.upsert", payload)
    );
  }

  async botInbox(offset = 0): Promise<BotInbox> {
    const inbox = await this.withAutoFallback<BotInbox>(
      () => this.directJson<BotInbox>(`/api/inbox/bots?offset=${offset}`),
      async () => {
        const base = normalizeBaseUrl(this.machine.supabaseUrl!);
        const id = encodeURIComponent(this.machine.supabaseMachineId!);
        const res = await this.fetchImpl(
          `${base}/rest/v1/tm_cloud_state?machine_id=eq.${id}&namespace=eq.bots&select=state_json`,
          { headers: await this.supabaseRestHeaders() }
        );
        if (!res.ok) throw new Error("Couldn’t load the synced inbox.");
        const rows = await res.json() as Array<{ state_json?: Partial<BotInbox> }>;
        const data = rows[0]?.state_json;
        if (!data?.cards) throw new Error("Waiting for the first inbox sync.");
        const cards = data.cards.filter(card => card.status === "open");
        return { bots: data.bots ?? [], cards, open_count: data.open_count ?? cards.length,
          watch_runs: data.watch_runs ?? [], relay: true };
      }
    );
    // Inbox refreshes × 40 recent scans. Older hosts and relay snapshots can
    // still include source addresses and diagnostics the phone never needs.
    const scans = (inbox.watch_runs ?? []).slice(0, 40).map(
      ({ id, bot_id, routine_id, ended_at, outcome, scanned, new_items }) =>
        ({ id, bot_id, routine_id, ended_at, outcome, scanned, new_items })
    );
    return { ...inbox, watch_runs: scans };
  }

  async listBotCards(botId: string, status = ""): Promise<BotCard[]> {
    return this.withAutoFallback(
      async () => {
        const res = await this.directJson<{ cards: BotCard[] }>(
          `/api/bots/${encodeURIComponent(botId)}/cards${status ? `?status=${encodeURIComponent(status)}` : ""}`
        );
        return res.cards ?? [];
      },
      async () => {
        const base = normalizeBaseUrl(this.machine.supabaseUrl!);
        const res = await this.fetchImpl(
          `${base}/rest/v1/tm_cloud_state?machine_id=eq.${encodeURIComponent(
            this.machine.supabaseMachineId!
          )}&namespace=eq.bots&select=state_json`,
          { headers: await this.supabaseRestHeaders() }
        );
        if (!res.ok) throw new Error(`Could not load bot cards (${res.status}).`);
        const rows = (await res.json()) as Array<{ state_json?: { cards?: BotCard[] } }>;
        const all = rows[0]?.state_json?.cards ?? [];
        return all.filter(
          (c) => c.bot_id === botId && (!status || c.status === status)
        );
      }
    );
  }

  async answerBotCard(
    botId: string,
    cardId: string,
    body: { choice?: string[]; text?: string; skipped?: boolean; via?: string; action?: string }
  ): Promise<{ ok: boolean; card: BotCard; next_card?: BotCard | null }> {
    return this.withAutoFallback(
      () =>
        this.directJson(
          `/api/bots/${encodeURIComponent(botId)}/cards/${encodeURIComponent(cardId)}/answer`,
          { method: "POST", body }
        ),
      () =>
        this.sendRelayCommand("card.answer", {
          bot_id: botId,
          card_id: cardId,
          ...body,
        })
    );
  }

  async sendBotDraftCard(
    botId: string,
    cardId: string,
    body: {
      via: "tap" | "voice" | "typed";
      transcript?: string;
      via_push_to_talk?: boolean;
      ms_since_readback?: number;
      draft_changed_since_readback?: boolean;
      reviewed_payload: BotCard["payload"];
    }
  ): Promise<{ ok: boolean; card: BotCard; result: unknown }> {
    return this.withAutoFallback(
      () =>
        this.directJson(
          `/api/bots/${encodeURIComponent(botId)}/cards/${encodeURIComponent(cardId)}/send`,
          { method: "POST", body }
        ),
      () =>
        this.sendRelayCommand("card.send", {
          bot_id: botId,
          card_id: cardId,
          ...body,
        })
    );
  }

  async listBotPages(botId: string): Promise<BotPage[]> {
    return this.withAutoFallback(
      async () => {
        const res = await this.directJson<{ pages: BotPage[] }>(
          `/api/bots/${encodeURIComponent(botId)}/pages`
        );
        return res.pages ?? [];
      },
      async () => {
        const base = normalizeBaseUrl(this.machine.supabaseUrl!);
        const res = await this.fetchImpl(
          `${base}/rest/v1/tm_cloud_state?machine_id=eq.${encodeURIComponent(
            this.machine.supabaseMachineId!
          )}&namespace=eq.bots&select=state_json`,
          { headers: await this.supabaseRestHeaders() }
        );
        if (!res.ok) throw new Error(`Could not load pages (${res.status}).`);
        const rows = (await res.json()) as Array<{ state_json?: { pages?: BotPage[] } }>;
        return (rows[0]?.state_json?.pages ?? []).filter((p) => p.bot_id === botId);
      }
    );
  }

  async getBotPage(botId: string, pageId: string): Promise<BotPage> {
    return this.withAutoFallback(
      async () => {
        const res = await this.directJson<{ page: BotPage }>(
          `/api/bots/${encodeURIComponent(botId)}/pages/${encodeURIComponent(pageId)}`
        );
        return res.page;
      },
      async () => {
        const pages = await this.listBotPages(botId);
        const found = pages.find((p) => p.id === pageId);
        if (!found) throw new Error(`Page ${pageId} not found`);
        return found;
      }
    );
  }

  async listBotTasks(botId: string): Promise<BotTask[]> {
    return this.withAutoFallback(
      async () => {
        const res = await this.directJson<{ tasks: BotTask[] }>(
          `/api/bots/${encodeURIComponent(botId)}/tasks`
        );
        return res.tasks ?? [];
      },
      async () => {
        const base = normalizeBaseUrl(this.machine.supabaseUrl!);
        const res = await this.fetchImpl(
          `${base}/rest/v1/tm_cloud_state?machine_id=eq.${encodeURIComponent(
            this.machine.supabaseMachineId!
          )}&namespace=eq.bots&select=state_json`,
          { headers: await this.supabaseRestHeaders() }
        );
        if (!res.ok) throw new Error(`Could not load tasks (${res.status}).`);
        const rows = (await res.json()) as Array<{ state_json?: { tasks?: BotTask[] } }>;
        return (rows[0]?.state_json?.tasks ?? []).filter((t) => t.bot_id === botId);
      }
    );
  }

  async listComputerSessions(): Promise<ComputerSessionSummary[]> {
    return this.withAutoFallback(
      async () => {
        const res = await this.directJson<{ sessions: ComputerSessionSummary[] }>(
          "/api/computer/sessions"
        );
        return res.sessions ?? [];
      },
      async () => {
        const base = normalizeBaseUrl(this.machine.supabaseUrl!);
        const res = await this.fetchImpl(
          `${base}/rest/v1/tm_computer_state?machine_id=eq.${encodeURIComponent(
            this.machine.supabaseMachineId!
          )}&select=sessions_json`,
          { headers: await this.supabaseRestHeaders() }
        );
        if (!res.ok) throw new Error(`Could not load sessions (${res.status}).`);
        const rows = (await res.json()) as Array<{ sessions_json?: ComputerSessionSummary[] }>;
        return rows[0]?.sessions_json ?? [];
      }
    );
  }

  async getComputerSession(id: string): Promise<ComputerSessionSummary> {
    return this.withAutoFallback(
      () => this.directJson<ComputerSessionSummary>(`/api/computer/sessions/${encodeURIComponent(id)}`),
      async () => {
        const sessions = await this.listComputerSessions();
        const found = sessions.find((s) => s.id === id);
        if (!found) throw new Error(`Computer session ${id} not found`);
        return found;
      }
    );
  }

  async listBotMessages(botId: string, afterSeq = 0, knownSessions?: ComputerSessionSummary[]): Promise<BotMessageRow[]> {
    if (this.canDirect()) {
      const summaries = knownSessions ?? (await this.listComputerSessions());
      const matching = summaries.filter((x) => (x.bot_id || "taskmaster-pa") === botId).slice(0, 12);
      const detailed = await Promise.all(
        matching.map(async (s) => {
          const isTerminal = s.status === "done" || s.status === "failed" || s.status === "cancelled";
          const cacheKey = `${s.status}:${s.finished_at ?? ""}:${s.step_count ?? ""}`;
          if (isTerminal) {
            const cached = this.sessionDetailCache.get(s.id);
            if (cached && cached.key === cacheKey) {
              return cached.detail;
            }
          }
          const detail = await this.getComputerSession(s.id).catch(() => s);
          if (detail.status === "done" || detail.status === "failed" || detail.status === "cancelled") {
            this.sessionDetailCache.set(s.id, {
              key: `${detail.status}:${detail.finished_at ?? ""}:${detail.step_count ?? ""}`,
              detail,
            });
            if (this.sessionDetailCache.size > 100) {
              const oldest = this.sessionDetailCache.keys().next().value;
              if (oldest !== undefined) this.sessionDetailCache.delete(oldest);
            }
          }
          return detail;
        })
      );
      const rows: BotMessageRow[] = [];
      let seq = 1;
      for (const s of detailed.reverse()) {
        rows.push({
          message_key: `${s.id}:task`,
          seq: seq++,
          bot_id: botId,
          session_id: s.id,
          role: "user",
          text: s.task,
        });
        for (const a of s.job?.asides ?? []) {
          rows.push({
            message_key: `${s.id}:aside_q:${a.ts}`,
            seq: seq++,
            bot_id: botId,
            session_id: s.id,
            role: "user",
            text: a.question,
          });
          rows.push({
            message_key: `${s.id}:aside_a:${a.ts}`,
            seq: seq++,
            bot_id: botId,
            session_id: s.id,
            role: "aside",
            text: a.answer,
          });
        }
        for (const st of s.job?.steers ?? []) {
          rows.push({
            message_key: `${s.id}:steer:${st.ts}`,
            seq: seq++,
            bot_id: botId,
            session_id: s.id,
            role: "steer",
            text: st.text,
          });
        }
        if (s.final_reply?.trim()) {
          rows.push({
            message_key: `${s.id}:reply`,
            seq: seq++,
            bot_id: botId,
            session_id: s.id,
            role: "assistant",
            text: s.final_reply,
          });
        }
      }
      return afterSeq > 0 ? rows.filter((r) => r.seq > afterSeq) : rows;
    }

    if (!this.canSupabase()) return [];
    const base = normalizeBaseUrl(this.machine.supabaseUrl!);
    const q =
      `${base}/rest/v1/tm_bot_messages?machine_id=eq.${encodeURIComponent(
        this.machine.supabaseMachineId!
      )}&bot_id=eq.${encodeURIComponent(botId)}&seq=gt.${afterSeq}&order=seq.${afterSeq ? "asc" : "desc"}&limit=200`;
    const res = await this.fetchImpl(q, { headers: await this.supabaseRestHeaders() });
    if (!res.ok) throw new Error(`Could not load messages (${res.status}).`);
    // Initial snapshots take the newest page. Cursor-based catch-up must not skip rows.
    const rows = (await res.json()) as BotMessageRow[];
    return afterSeq ? rows : rows.reverse();
  }

  async startComputerSession(input: {
    harness?: string;
    model?: string;
    task: string;
    bot_id?: string;
    parent_session_id?: string;
    /** Ids from `sendFile`. */
    attachments?: string[];
  }, options?: {singleAttempt?: boolean}): Promise<ComputerSessionSummary> {
    // Do not replay a confirmed action if the first transport loses its response.
    return this.withAutoFallback(
      () =>
        this.directJson<ComputerSessionSummary>("/api/computer/sessions", {
          method: "POST",
          body: input,
        }),
      () => this.sendRelayCommand<ComputerSessionSummary>("computer.start", input),
      options?.singleAttempt
    );
  }

  async askComputerSession(
    sessionId: string,
    question: string,
    allowModel = true
  ): Promise<{ aside: BotAside; session?: ComputerSessionSummary | null }> {
    return this.withAutoFallback(
      () =>
        this.directJson<{ aside: BotAside; session?: ComputerSessionSummary | null }>(
          `/api/computer/sessions/${encodeURIComponent(sessionId)}/ask`,
          { method: "POST", body: { question, allow_model: allowModel } }
        ),
      () =>
        this.sendRelayCommand<{ aside: BotAside; session?: ComputerSessionSummary | null }>(
          "computer.ask",
          { session_id: sessionId, question, allow_model: allowModel }
        )
    );
  }

  async steerComputerSession(
    sessionId: string,
    text: string,
    options?: {singleAttempt?: boolean}
  ): Promise<{ outcome: string }> {
    return this.withAutoFallback(
      () =>
        this.directJson<{ outcome: string }>(
          `/api/computer/sessions/${encodeURIComponent(sessionId)}/steer`,
          { method: "POST", body: { text } }
        ),
      () =>
        this.sendRelayCommand<{ outcome: string }>("computer.steer", {
          session_id: sessionId,
          text,
        }),
      options?.singleAttempt
    );
  }

  /** Talk to a bot while it works: answered at once, passed on to its work, or kept for after. */
  async talkComputerSession(sessionId: string, text: string): Promise<{ kind: "talk" | "change" | "later"; say: string }> {
    type Said = { kind: "talk" | "change" | "later"; say: string };
    // Sent once. A second copy could change the work twice.
    return this.withAutoFallback(
      () => this.directJson<Said>(`/api/computer/sessions/${encodeURIComponent(sessionId)}/talk`, { method: "POST", body: { text } }),
      () => this.sendRelayCommand<Said>("computer.talk", { session_id: sessionId, text }, 45000),
      true
    );
  }

  /** Where words were said in any bot's chat, newest first. */
  async searchChats(query: string): Promise<ChatHit[]> {
    const { hits } = await this.withAutoFallback(
      () => this.directJson<{ hits?: ChatHit[] }>(`/api/computer/search?q=${encodeURIComponent(query)}`),
      () => this.sendRelayCommand<{ hits?: ChatHit[] }>("computer.search", { q: query })
    );
    return hits ?? [];
  }

  /** Takes back something a bot kept from a correction. */
  /** AFK Mode for one bot, from now on. */
  async setAfk(botId: string, on: boolean): Promise<void> {
    await this.withAutoFallback(
      () => this.directJson(`/api/bots/${encodeURIComponent(botId)}/afk`, { method: "POST", body: { on } }),
      () => this.sendRelayCommand("bot.afk", { bot_id: botId, on })
    );
  }

  async forgetLesson(memoryId: string): Promise<void> {
    await this.withAutoFallback(
      () => this.directJson(`/api/memories/${encodeURIComponent(memoryId)}/delete`, { method: "POST", body: {} }),
      () => this.sendRelayCommand("memory.delete", { id: memoryId })
    );
  }

  /** Puts a file from the phone on the computer. Direct connections only: it would not fit the relay. */
  async sendFile(name: string, dataBase64: string, onPart?: (part: number) => void): Promise<{ id: string; title: string }> {
    if (!this.canDirect()) throw new Error("Sending files needs a direct connection to your computer.");
    const body = { name, data_base64: dataBase64 };
    if (!onPart || typeof XMLHttpRequest === "undefined") return this.directJson("/api/computer/files", { method: "POST", body });
    // `fetch` says nothing on the way, so nobody could tell a slow line from a dead one.
    return new Promise((resolve, reject) => {
      const send = new XMLHttpRequest();
      let quiet: ReturnType<typeof setTimeout>;
      const alive = () => {
        clearTimeout(quiet);
        quiet = setTimeout(() => send.abort(), 45_000);
      };
      const lost = () => { clearTimeout(quiet); reject(new Error("The connection broke on the way. Try again.")); };
      send.open("POST", `${this.directBase()}/api/computer/files`);
      for (const [key, value] of Object.entries(this.directHeaders())) send.setRequestHeader(key, value);
      send.upload.onprogress = (e) => { alive(); if (e.total > 0) onPart(Math.min(1, e.loaded / e.total)); };
      send.onerror = lost;
      send.onabort = lost;
      send.onload = () => {
        clearTimeout(quiet);
        let got: { id?: string; title?: string; error?: unknown } = {};
        try { got = JSON.parse(send.responseText || "{}"); } catch { /* said below */ }
        if (send.status >= 200 && send.status < 300 && got.id) resolve(got as { id: string; title: string });
        else reject(new DaemonError(String(got.error || `Request failed (${send.status})`)));
      };
      alive();
      send.send(JSON.stringify(body));
    });
  }

  async cancelComputerSession(sessionId: string, options?: {singleAttempt?: boolean}): Promise<{ ok: boolean }> {
    return this.withAutoFallback(
      () =>
        this.directJson<{ ok: boolean }>(
          `/api/computer/sessions/${encodeURIComponent(sessionId)}/cancel`,
          { method: "POST", body: {} }
        ),
      () => this.sendRelayCommand<{ ok: boolean }>("computer.cancel", { session_id: sessionId }),
      options?.singleAttempt
    );
  }

  async resumeComputerSession(sessionId: string, note?: string, handoff_id?: string): Promise<ComputerSessionSummary> {
    return this.withAutoFallback(
      () =>
        this.directJson<ComputerSessionSummary>(
          `/api/computer/sessions/${encodeURIComponent(sessionId)}/resume`,
          { method: "POST", body: { note, handoff_id } }
        ),
      () =>
        this.sendRelayCommand<ComputerSessionSummary>("computer.resume", {
          session_id: sessionId,
          note, handoff_id,
        }),
      Boolean(handoff_id)
    );
  }

  /**
   * Fallback TTS via daemon / Supabase relay when on-device Kokoro is unavailable.
   * Returns base64 WAV + whether cloud provider TTS had to run.
   */
  async synthesizeSpeech(
    text: string,
    opts?: { voice?: string; botId?: string }
  ): Promise<{ wavBase64: string; engine?: string | null; cloudFallback: boolean }> {
    if (this.canDirect()) {
      try {
        const base = this.directBase();
        if (!base) throw new Error("No direct endpoint");
        const res = await this.fetchImpl(`${base}/api/computer/voice/speak`, {
          method: "POST",
          headers: this.directHeaders(),
          body: JSON.stringify({ text, voice: opts?.voice, bot_id: opts?.botId }),
        });
        if (!res.ok) throw new Error(`Voice speak failed (${res.status})`);
        const engine = res.headers.get("x-tm-tts-engine");
        const cloudFallback = res.headers.get("x-tm-voice-fallback") === "cloud";
        const buf = await res.arrayBuffer();
        const bytes = new Uint8Array(buf);
        let binary = "";
        for (let i = 0; i < bytes.length; i += 8192) binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
        const wavBase64 = btoa(binary);
        return { wavBase64, engine, cloudFallback };
      } catch (err) {
        if (!this.canSupabase()) throw err;
        this.machine = { ...this.machine, tier: "relay" };
      }
    }
    const relay = await this.sendRelayCommand<{
      wav_base64?: string;
      engine?: string | null;
      cloud_fallback?: boolean;
    }>("voice.speak", { text, voice: opts?.voice, bot_id: opts?.botId }, 20000);
    return {
      wavBase64: relay.wav_base64 ?? "",
      engine: relay.engine ?? null,
      cloudFallback: Boolean(relay.cloud_fallback),
    };
  }

  /** Live bot message & job updates via Supabase Realtime when off LAN/Tailscale. */
  subscribeBotMessages(
    botId: string,
    handlers: {
      onMessage?: (row: BotMessageRow) => void;
      onComputerState?: (sessions: ComputerSessionSummary[]) => void;
      onError?: (err: Error) => void;
    },
    /** The turn that runs now. On the direct road its words come from the computer itself. */
    working?: string
  ): StreamSubscription {
    if (working && this.canDirect()) return this.followTurn(botId, working, handlers);
    if (!this.canSupabase()) {
      return { close: () => undefined };
    }
    const base = normalizeBaseUrl(this.machine.supabaseUrl!);
    const wsUrl = `${base.replace(/^http/i, "ws")}/realtime/v1/websocket?apikey=${encodeURIComponent(
      this.machine.supabaseAnonKey!
    )}&vsn=1.0.0`;
    let ws: WebSocket | null = null;
    let heartbeat: ReturnType<typeof setInterval> | null = null;
    let closed = false;

    let retry: ReturnType<typeof setTimeout> | undefined;
    let backoff = 1000;
    const reconnect = () => {
      if (heartbeat) clearInterval(heartbeat);
      if (closed) return;
      retry = setTimeout(connect, backoff);
      backoff = Math.min(30000, backoff * 2);
    };
    const connect = () => {
      if (closed) return;
      try {
        const socket = new WebSocket(wsUrl);
        ws = socket;
        socket.onclose = reconnect;
        const topic = `realtime:public:tm_bot_messages:machine_id=eq.${this.machine.supabaseMachineId}`;
        socket.onopen = () => {
          if (closed || !ws) return;
          void this.refreshSupabaseIfNeeded().then(() => {
            if (closed || ws !== socket || socket.readyState !== 1) return;
            socket.send(
            JSON.stringify({
              topic,
              event: "phx_join",
              payload: {
                access_token: this.machine.supabasePhoneToken,
                config: {
                  postgres_changes: [
                    {
                      event: "*",
                      schema: "public",
                      table: "tm_bot_messages",
                      filter: `machine_id=eq.${this.machine.supabaseMachineId}`,
                    },
                    {
                      event: "*",
                      schema: "public",
                      table: "tm_computer_state",
                      filter: `machine_id=eq.${this.machine.supabaseMachineId}`,
                    },
                  ],
                },
              },
              ref: "bot-sync-1",
            })
            );
            heartbeat = setInterval(() => {
              if (socket.readyState === 1) {
                socket.send(
                  JSON.stringify({ topic: "phoenix", event: "heartbeat", payload: {}, ref: "hb" })
                );
              }
            }, 25_000);
          }).catch(() => socket.close());
        };
        socket.onmessage = (msg) => {
          try {
            const parsed = JSON.parse(String(msg.data)) as {
              event?: string;
              payload?: {
                status?: string;
                data?: {
                  table?: string;
                  record?: {
                    machine_id?: string;
                    bot_id?: string;
                    sessions_json?: ComputerSessionSummary[];
                  } & Partial<BotMessageRow>;
                };
              };
            };
            if (closed || ws !== socket) return;
            if (parsed.event === "phx_error" || parsed.event === "phx_close" ||
              (parsed.event === "phx_reply" && parsed.payload?.status === "error")) {
              socket.close();
              return;
            }
            const rec = parsed.payload?.data?.record;
            const tbl = parsed.payload?.data?.table;
            if (!rec || rec.machine_id !== this.machine.supabaseMachineId) return;
            backoff = 1000;
            if (tbl === "tm_bot_messages" && rec.bot_id === botId && rec.message_key) {
              handlers.onMessage?.(rec as BotMessageRow);
            } else if (tbl === "tm_computer_state" && Array.isArray(rec.sessions_json)) {
              handlers.onComputerState?.(rec.sessions_json);
            }
          } catch {
            // Ignore malformed Phoenix frames.
          }
        };
        socket.onerror = () => {
          if (!closed) handlers.onError?.(new Error("Supabase bot realtime error"));
        };
      } catch (err) {
        handlers.onError?.(err instanceof Error ? err : new Error(String(err)));
        reconnect();
      }
    };
    connect();

    return {
      close: () => {
        closed = true;
        clearTimeout(retry);
        if (heartbeat) clearInterval(heartbeat);
        try {
          ws?.close();
        } catch {
          // Ignore close errors.
        }
      },
    };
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
    await this.withAutoFallback(
      () =>
        this.directJson(`/api/runs/${encodeURIComponent(runId)}/flags`, {
          method: "POST",
          body: hours === null ? { unsnooze: true } : { snooze_seconds: Math.max(60, Math.round(hours * 3600)) },
        }),
      () =>
        this.sendRelayCommand("run.flags", {
          run_id: runId,
          ...(hours === null ? { unsnooze: true } : { snooze_seconds: Math.max(60, Math.round(hours * 3600)) }),
        })
    );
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
      after: String(cursors?.after ?? 0),
      agents_after: String(cursors?.agentsAfter ?? 0),
    });
    const url = `${base}/api/runs/${encodeURIComponent(runId)}/stream?${params.toString()}`;
    const controller = new AbortController();
    let closed = false;

    void (async () => {
      try {
        const res = await this.fetchStream(url, {
          headers: this.directHeaders({ Accept: "text/event-stream" }),
          signal: controller.signal,
        });
        if (!res.ok || !res.body) {
          throw new Error(`SSE stream failed (${res.status})`);
        }
        const reader = res.body.getReader();
        const decoder = new TextDecoder();
        let buffer = "";
        let idle = false;
        const streamHandlers = {
          ...handlers,
          onIdle(phase: string) {
            idle = true;
            handlers.onIdle?.(phase);
          },
        };
        while (!closed) {
          const { done, value } = await reader.read();
          if (done) {
            if (!closed && !idle) handlers.onError?.(new Error("Live updates stopped."));
            break;
          }
          buffer += decoder.decode(value, { stream: true });
          const frames = buffer.split(/\r?\n\r?\n/);
          buffer = frames.pop() ?? "";
          for (const frame of frames) {
            dispatchSseFrame(frame, streamHandlers);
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

  async getComputerStatus(): Promise<ComputerStatusSummary> {
    return this.withAutoFallback(
      async () => {
        const [caps, ext] = await Promise.all([
          this.directJson<ComputerStatusSummary>("/api/computer/status"),
          this.directJson<{ status: ChromeExtensionStatusSummary }>("/api/extension/status").catch(() => null),
        ]);
        return normalizeComputerStatus(caps, ext?.status);
      },
      async () => {
        const base = normalizeBaseUrl(this.machine.supabaseUrl!);
        const res = await this.fetchImpl(
          `${base}/rest/v1/tm_cloud_state?machine_id=eq.${encodeURIComponent(
            this.machine.supabaseMachineId!
          )}&namespace=eq.computer_status&select=state_json`,
          { headers: await this.supabaseRestHeaders() }
        );
        if (res.ok) {
          const rows = (await res.json()) as Array<{
            state_json?: {
              capabilities?: ComputerStatusSummary;
              chrome_extension?: ChromeExtensionStatusSummary;
            };
          }>;
          const row = rows[0]?.state_json;
          if (row?.capabilities) {
            return normalizeComputerStatus(row.capabilities, row.chrome_extension);
          }
        }
        const live = await this.sendRelayCommand<{
          capabilities: ComputerStatusSummary;
          chrome_extension?: ChromeExtensionStatusSummary;
        }>("computer.status");
        return normalizeComputerStatus(live.capabilities, live.chrome_extension);
      }
    );
  }

  async setComputerEnabled(enabled: boolean): Promise<void> {
    await this.withAutoFallback(
      () => this.directJson("/api/computer/toggle", { method: "POST", body: { enabled } }),
      () => this.sendRelayCommand("computer.toggle", { enabled })
    );
  }

  async setComputerMode(mode: "host" | "virtual"): Promise<void> {
    await this.withAutoFallback(
      () => this.directJson("/api/computer/mode", { method: "POST", body: { mode } }),
      () => this.sendRelayCommand("computer.mode", { mode })
    );
  }

  async setExtensionPaused(paused: boolean): Promise<void> {
    await this.withAutoFallback(
      () => this.directJson("/api/extension/config", { method: "POST", body: { paused } }),
      () => this.sendRelayCommand("extension.pause", { paused })
    );
  }

  /** The words of one running turn as they are written: one stream × at most ten rows a second. */
  private followTurn(botId: string, id: string, handlers: { onMessage?: (row: BotMessageRow) => void }): StreamSubscription {
    const controller = new AbortController();
    const { signal } = controller;
    let text = "";
    let timer: ReturnType<typeof setTimeout> | undefined;
    const tell = (via: "local-stream" | "typed") => {
      clearTimeout(timer);
      timer = undefined;
      if (!signal.aborted) handlers.onMessage?.({ bot_id: botId, session_id: id, role: "assistant", message_key: id + ":reply", text, via } as BotMessageRow);
    };
    const take = (event: string, data: string) => {
      const row = JSON.parse(data) as { text?: string; status?: string; final_reply?: string; stream_text?: string };
      if (event === "snapshot") {
        const over = row.status !== "running";
        text = (over && row.final_reply) || row.stream_text || "";
        if (over ? row.final_reply : text) tell(over ? "typed" : "local-stream");
        return over;
      }
      if (event === "text_reset") text = "";
      else if (event === "text_delta" && row.text) text += row.text;
      else return false;
      timer ??= setTimeout(() => tell("local-stream"), 100);
      return false;
    };
    const run = async () => {
      let wait = 1000;
      while (!signal.aborted) {
        try {
          if (this.canDirect()) {
            const res = await this.fetchStream(`${this.directBase()}/api/computer/sessions/${encodeURIComponent(id)}/stream`, {
              headers: this.directHeaders({ Accept: "text/event-stream" }), signal,
            });
            if (res.status === 404 || res.status === 401 || !res.body) return;
            const reader = res.body.getReader();
            const decoder = new TextDecoder();
            let buffer = "";
            while (!signal.aborted) {
              const { done, value } = await reader.read();
              if (done) break;
              wait = 1000;
              buffer += decoder.decode(value, { stream: true });
              const blocks = buffer.split(/\r?\n\r?\n/);
              buffer = blocks.pop() ?? "";
              for (const block of blocks) {
                const lines = block.split(/\r?\n/);
                const event = lines.find((l) => l.startsWith("event:"))?.slice(6).trim() ?? "";
                const data = lines.filter((l) => l.startsWith("data:")).map((l) => l.slice(5)).join("\n");
                if (data && take(event, data)) return;
              }
            }
          }
        } catch {
          // The road may be back in a moment. The poll keeps the chat right until then.
        }
        if (signal.aborted) return;
        await new Promise((r) => setTimeout(r, wait));
        wait = Math.min(15_000, wait * 2);
      }
    };
    void run();
    return { close: () => { clearTimeout(timer); controller.abort(); } };
  }

  subscribeDesktop(onFrame: (frame: ComputerScreenSnapshot) => void, onStop: () => void, session?: string): StreamSubscription {
    const controller = new AbortController();
    const signal = controller.signal;
    const base = this.directBase();
    const run = async () => {
      while (!signal.aborted && base && this.canDirect()) {
        const response = await this.fetchStream(base + "/api/computer/screen/stream" + (session ? "?session_id=" + encodeURIComponent(session) : ""), {
          headers: this.directHeaders({Accept: "application/x-ndjson"}), signal,
        });
        if (!response.ok || !response.body) return;
        const reader = response.body.getReader();
        const decoder = new TextDecoder();
        let buffer = "";
        let seen = false;
        while (!signal.aborted) {
          const {done, value} = await reader.read();
          if (done || signal.aborted) break;
          buffer += decoder.decode(value, {stream:true});
          if (buffer.length > 8 * 1024 * 1024) return;
          const lines = buffer.split("\n");
          buffer = lines.pop() ?? "";
          for (const line of lines) {
            const frame = JSON.parse(line);
            if (frame.unchanged && seen) continue;
            if (!frame.data || !/^image\/(jpeg|png|webp)$/.test(frame.mime)) return;
            seen = true;
            onFrame({...frame, source:"desktop", direct:true});
          }
        }
        if (!seen || buffer) return;
      }
    };
    const finish = () => {
      if (!signal.aborted) {
        controller.abort();
        onStop();
      }
    };
    void run().then(finish, finish);
    return { close: () => controller.abort() };
  }

  async captureComputerScreen(
    source: "desktop" | "chrome" = "desktop",
    since?: string,
    /** Whose computer: the bot's of this chat. Without it, the one the computer is set to. */
    session?: string
  ): Promise<ComputerScreenSnapshot> {
    return this.withAutoFallback<ComputerScreenSnapshot>(
      async () => {
        if (source === "chrome") {
          const res = await this.directJson<{
            frame?: { mime?: string; data_base64?: string; hash?: string; url?: string; title?: string };
            stale?: boolean;
          }>("/api/extension/screen?fresh=1");
          return {
            source: "chrome",
            mime: res.frame?.mime ?? "image/jpeg",
            data: res.frame?.data_base64 ?? null,
            hash: res.frame?.hash ?? null,
            url: res.frame?.url ?? null,
            title: res.frame?.title ?? null,
            stale: res.stale,
          };
        }
        const res = await this.directJson<{
          mime?: string;
          data?: string;
          hash?: string;
          unchanged?: boolean;
        }>("/api/computer/screen", {
          method: "POST",
          body: { compact: true, ...(since ? { since_hash: since } : {}), ...(session ? { session_id: session, watch: true } : {}) },
        });
        return {
          source: "desktop",
          direct: true,
          mime: res.mime ?? "image/jpeg",
          data: res.data ?? null,
          hash: res.hash ?? null,
          unchanged: res.unchanged,
        };
      },
      async () => {
        const payload: Record<string, unknown> = { source };
        if (since) payload.since_hash = since;
        if (session) payload.session_id = session;
        const res = await this.sendRelayCommand<{
          source?: string;
          mime?: string;
          data?: string;
          hash?: string;
          url?: string;
          title?: string;
          unchanged?: boolean;
        }>("computer.screen", payload, 20000);
        return {
          source: res.source === "chrome" ? "chrome" : "desktop",
          mime: res.mime ?? "image/jpeg",
          data: res.data ?? null,
          hash: res.hash ?? null,
          url: res.url ?? null,
          title: res.title ?? null,
          unchanged: res.unchanged,
        };
      }
    );
  }

  private openSupabaseRealtime(runId: string, handlers: StreamHandlers): StreamSubscription {
    const base = normalizeBaseUrl(this.machine.supabaseUrl!);
    const wsUrl = `${base.replace(/^http/i, "ws")}/realtime/v1/websocket?apikey=${encodeURIComponent(
      this.machine.supabaseAnonKey!
    )}&vsn=1.0.0`;
    let ws: WebSocket | null = null;
    let heartbeat: ReturnType<typeof setInterval> | null = null;
    let retry: ReturnType<typeof setTimeout> | null = null;
    let closed = false;
    let attempts = 0;
    const topic = `realtime:public:tm_runs:machine_id=eq.${this.machine.supabaseMachineId}`;

    const stopHeartbeat = () => {
      if (heartbeat) {
        clearInterval(heartbeat);
        heartbeat = null;
      }
    };

    const connect = () => {
      if (closed) return;
      stopHeartbeat();
      try {
        ws = new WebSocket(wsUrl);
        ws.onopen = () => {
          if (closed || !ws) return;
          attempts = 0;
          void this.refreshSupabaseIfNeeded().finally(() => {
            if (closed || !ws || ws.readyState !== 1) return;
            ws.send(
              JSON.stringify({
                topic,
                event: "phx_join",
                payload: {
                  access_token: this.machine.supabasePhoneToken,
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
            stopHeartbeat();
            heartbeat = setInterval(() => {
              if (ws && ws.readyState === 1) {
                ws.send(JSON.stringify({ topic: "phoenix", event: "heartbeat", payload: {}, ref: "hb" }));
              }
            }, 25_000);
          });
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
        ws.onclose = () => {
          stopHeartbeat();
          if (closed) return;
          attempts = Math.min(attempts + 1, 5);
          retry = setTimeout(connect, Math.min(15_000, 500 * 2 ** attempts));
        };
      } catch (err) {
        handlers.onError?.(err instanceof Error ? err : new Error(String(err)));
        if (!closed) {
          attempts = Math.min(attempts + 1, 5);
          retry = setTimeout(connect, Math.min(15_000, 500 * 2 ** attempts));
        }
      }
    };
    connect();

    return {
      close: () => {
        closed = true;
        stopHeartbeat();
        if (retry) clearTimeout(retry);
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
