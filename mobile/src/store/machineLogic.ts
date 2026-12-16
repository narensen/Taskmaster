import type { MachineProfile, MachineRole, TransportTier } from "../types";

export interface ParsedPairingPayload {
  directUrl?: string;
  tailscaleUrl?: string;
  code?: string;
  token?: string;
  name?: string;
  role?: MachineRole;
  supabaseUrl?: string;
  supabaseAnonKey?: string;
  supabaseMachineId?: string;
  supabasePhoneToken?: string;
}

export function isTailscaleHost(url: string): boolean {
  try {
    const host = new URL(url).hostname;
    if (host.endsWith(".ts.net")) return true;
    const m = /^100\.(\d+)\.(\d+)\.(\d+)$/.exec(host);
    if (!m) return false;
    const second = Number(m[1]);
    return second >= 64 && second <= 127;
  } catch {
    return false;
  }
}

export function normalizeBaseUrl(raw: string): string {
  const trimmed = raw.trim().replace(/\/+$/, "");
  if (!trimmed) return "";
  if (/^https?:\/\//i.test(trimmed)) return trimmed;
  return `http://${trimmed}`;
}

/**
 * Parse a Taskmaster pairing link or QR payload in any supported format:
 * - `taskmaster://pair#url=...&code=...&tailscale=...&name=...&role=oracle-vm`
 * - `http://100.x.y.z:8737/pair#code=ABCD-1234`
 * - Raw JSON exported by `deploy/oracle-arm/setup-oracle-vm.sh` or `POST /api/connect/supabase/pair`
 */
export function parsePairingUri(raw: string): ParsedPairingPayload | null {
  const text = raw.trim();
  if (!text) return null;

  if (text.startsWith("{")) {
    try {
      const obj = JSON.parse(text) as Record<string, unknown>;
      const str = (k: string) =>
        typeof obj[k] === "string" && (obj[k] as string).trim()
          ? (obj[k] as string).trim()
          : undefined;
      const direct = str("directUrl") ?? str("direct_url") ?? str("url");
      const tailscale = str("tailscaleUrl") ?? str("tailscale_url");
      const roleRaw = str("role");
      const role: MachineRole | undefined =
        roleRaw === "oracle-vm" || roleRaw === "laptop" || roleRaw === "workstation"
          ? roleRaw
          : undefined;
      return {
        directUrl: direct ? normalizeBaseUrl(direct) : undefined,
        tailscaleUrl: tailscale ? normalizeBaseUrl(tailscale) : undefined,
        code: str("code"),
        token: str("token"),
        name: str("name") ?? str("machine_name"),
        role,
        supabaseUrl: str("supabaseUrl") ?? str("supabase_url"),
        supabaseAnonKey: str("supabaseAnonKey") ?? str("supabase_anon_key") ?? str("anon_key"),
        supabaseMachineId: str("supabaseMachineId") ?? str("machine_id"),
        supabasePhoneToken: str("supabasePhoneToken") ?? str("phone_token"),
      };
    } catch {
      return null;
    }
  }

  try {
    const normalized = text.replace(/^taskmaster:\/\//i, "https://taskmaster.local/");
    const parsed = new URL(normalized);
    const fragment = parsed.hash.replace(/^#/, "");
    const params = new URLSearchParams(fragment || parsed.search.replace(/^\?/, ""));

    const explicitUrl = params.get("url") ?? params.get("direct");
    const explicitTailscale = params.get("tailscale") ?? params.get("ts");
    const code = params.get("code") ?? undefined;
    const token = params.get("token") ?? undefined;
    const name = params.get("name") ?? undefined;
    const roleParam = params.get("role");
    const role: MachineRole | undefined =
      roleParam === "oracle-vm" || roleParam === "laptop" || roleParam === "workstation"
        ? roleParam
        : undefined;

    let directUrl = explicitUrl ? normalizeBaseUrl(explicitUrl) : undefined;
    let tailscaleUrl = explicitTailscale ? normalizeBaseUrl(explicitTailscale) : undefined;

    if (!text.toLowerCase().startsWith("taskmaster://")) {
      const origin = normalizeBaseUrl(parsed.origin);
      if (isTailscaleHost(origin)) {
        tailscaleUrl = tailscaleUrl ?? origin;
      } else {
        directUrl = directUrl ?? origin;
      }
    }

    if (directUrl && !tailscaleUrl && isTailscaleHost(directUrl)) {
      tailscaleUrl = directUrl;
      directUrl = undefined;
    }

    return {
      directUrl,
      tailscaleUrl,
      code,
      token,
      name,
      role,
      supabaseUrl: params.get("supabase_url") ?? undefined,
      supabaseAnonKey: params.get("anon_key") ?? undefined,
      supabaseMachineId: params.get("machine_id") ?? undefined,
      supabasePhoneToken: params.get("phone_token") ?? undefined,
    };
  } catch {
    return null;
  }
}

export interface ProbeResult {
  tier: TransportTier;
  activeEndpoint?: string;
  latencyMs?: number;
  online: boolean;
}

async function probeDirectEndpoint(
  baseUrl: string,
  timeoutMs = 1800,
  fetchImpl: typeof fetch = fetch
): Promise<{ endpoint: string; latencyMs: number } | null> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  const start = Date.now();
  try {
    const res = await fetchImpl(`${normalizeBaseUrl(baseUrl)}/api/health`, {
      method: "GET",
      signal: controller.signal,
    });
    if (!res.ok) return null;
    const data = (await res.json()) as { ok?: boolean };
    if (!data?.ok) return null;
    return { endpoint: normalizeBaseUrl(baseUrl), latencyMs: Math.max(1, Date.now() - start) };
  } catch {
    return null;
  } finally {
    clearTimeout(timer);
  }
}

/** Build Supabase PostgREST headers compatible with both legacy JWT anon keys and `sb_publishable_*` keys. */
export function supabaseAuthHeaders(
  anonKey: string,
  phoneToken?: string,
  extra?: Record<string, string>
): Record<string, string> {
  const headers: Record<string, string> = {
    apikey: anonKey,
    ...extra,
  };
  const bearer = (phoneToken || "").trim() || anonKey.trim();
  // Modern Supabase `sb_publishable_*` / `sb_secret_*` keys are NOT JWTs and cause HTTP 401 if sent as Bearer.
  if (bearer && !bearer.startsWith("sb_publishable_") && !bearer.startsWith("sb_secret_")) {
    headers.Authorization = `Bearer ${bearer}`;
  }
  return headers;
}

export async function probeMachineTier(
  machine: MachineProfile,
  fetchImpl: typeof fetch = fetch
): Promise<ProbeResult> {
  // Supabase Cloud Relay is the default standard transport whenever configured.
  if (machine.supabaseUrl && machine.supabaseAnonKey && machine.supabaseMachineId) {
    try {
      const controller = new AbortController();
      const timer = setTimeout(() => controller.abort(), 3000);
      const start = Date.now();
      const res = await fetchImpl(
        `${normalizeBaseUrl(machine.supabaseUrl)}/rest/v1/tm_machines?id=eq.${encodeURIComponent(
          machine.supabaseMachineId
        )}&select=id,online,last_seen_at`,
        {
          headers: supabaseAuthHeaders(machine.supabaseAnonKey, machine.supabasePhoneToken),
          signal: controller.signal,
        }
      );
      clearTimeout(timer);
      if (res.ok) {
        const rows = (await res.json()) as Array<{ online?: boolean }>;
        const isOnline = rows[0]?.online !== false;
        return {
          tier: isOnline ? "realtime" : "relay",
          activeEndpoint: normalizeBaseUrl(machine.supabaseUrl),
          latencyMs: Math.max(1, Date.now() - start),
          online: isOnline,
        };
      }
    } catch {
      // Fall through to direct LAN/Tailscale if configured, else report relay offline.
    }
  }

  const candidates = [machine.directUrl, machine.tailscaleUrl]
    .filter((u): u is string => Boolean(u && u.trim()))
    .map(normalizeBaseUrl);

  if (candidates.length > 0) {
    const results = await Promise.all(
      candidates.map((url) => probeDirectEndpoint(url, 1800, fetchImpl))
    );
    const reachable = results
      .filter((r): r is { endpoint: string; latencyMs: number } => r !== null)
      .sort((a, b) => a.latencyMs - b.latencyMs);
    const fastest = reachable[0];
    if (fastest) {
      return {
        tier: "direct",
        activeEndpoint: fastest.endpoint,
        latencyMs: fastest.latencyMs,
        online: true,
      };
    }
  }

  if (machine.supabaseUrl && machine.supabaseAnonKey && machine.supabaseMachineId) {
    return {
      tier: "relay",
      activeEndpoint: normalizeBaseUrl(machine.supabaseUrl),
      online: false,
    };
  }

  return { tier: "offline", online: false };
}

export interface LidCloseFailover {
  fromMachine: MachineProfile;
  targetVm: MachineProfile;
  message: string;
}

export function detectLidCloseFailover(
  activeMachine: MachineProfile | undefined,
  previousOnline: boolean,
  machines: MachineProfile[]
): LidCloseFailover | null {
  if (!activeMachine || activeMachine.role !== "laptop") return null;
  if (!previousOnline || activeMachine.online) return null;
  const oracleVm = machines.find(
    (m) => m.id !== activeMachine.id && m.role === "oracle-vm" && m.online
  );
  if (!oracleVm) return null;
  return {
    fromMachine: activeMachine,
    targetVm: oracleVm,
    message: `${activeMachine.name} went offline (lid closed?). Switch to ${oracleVm.name}?`,
  };
}
