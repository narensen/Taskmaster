import { toByteArray } from "base64-js";
import { openRoad, readRoad, roadBase, roadEndpoint } from "../transport/road";
import type { MachineProfile, MachineRole, PhoneRoad, TransportTier } from "../types";

export interface ParsedPairingPayload {
  alternate?: { url: string; code: string };
  directUrl?: string;
  tailscaleUrl?: string;
  road?: PhoneRoad;
  cloudId?: string;
  code?: string;
  token?: string;
  name?: string;
  role?: MachineRole;
  supabaseUrl?: string;
  supabaseAnonKey?: string;
  supabaseMachineId?: string;
  supabasePhoneToken?: string;
  /** Phone account email from a Cloud Relay link. Not a secret. */
  email?: string;
  /**
   * One-time phone password from a Cloud Relay link.
   * Use it only to sign in, then drop it. Never log, persist, or render it.
   */
  password?: string;
}

export interface SupabasePhoneSession {
  accessToken: string;
  refreshToken: string;
  /** ISO timestamp. Refresh shortly before this. */
  expiresAt: string;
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

function strField(obj: Record<string, unknown>, key: string): string | undefined {
  const value = obj[key];
  return typeof value === "string" && value.trim() ? value.trim() : undefined;
}

/** Cloud Relay QR JSON uses `url` for the project and camelCase ids. A plain export uses `url` as the daemon. */
function isRelayRecord(obj: Record<string, unknown>): boolean {
  return (
    typeof obj.anonKey === "string" ||
    typeof obj.machineId === "string" ||
    typeof obj.v === "number"
  );
}

function payloadFromRecord(obj: Record<string, unknown>): ParsedPairingPayload {
  const relay = isRelayRecord(obj);
  const directRaw = relay
    ? strField(obj, "directUrl") ?? strField(obj, "direct_url")
    : strField(obj, "directUrl") ?? strField(obj, "direct_url") ?? strField(obj, "url");
  const tailscaleRaw = strField(obj, "tailscaleUrl") ?? strField(obj, "tailscale_url");
  const roleRaw = strField(obj, "role");
  const role: MachineRole | undefined =
    roleRaw === "oracle-vm" || roleRaw === "vmware" || roleRaw === "laptop" || roleRaw === "workstation"
      ? roleRaw
      : relay
        ? "laptop"
        : undefined;
  const supabaseUrl =
    strField(obj, "supabaseUrl") ??
    strField(obj, "supabase_url") ??
    (relay ? strField(obj, "url") : undefined);
  return {
    directUrl: directRaw ? normalizeBaseUrl(directRaw) : undefined,
    tailscaleUrl: tailscaleRaw ? normalizeBaseUrl(tailscaleRaw) : undefined,
    code: strField(obj, "code"),
    token: strField(obj, "token"),
    name: strField(obj, "name") ?? strField(obj, "machine_name") ?? strField(obj, "machineName"),
    role,
    supabaseUrl: supabaseUrl ? normalizeBaseUrl(supabaseUrl) : undefined,
    supabaseAnonKey:
      strField(obj, "supabaseAnonKey") ??
      strField(obj, "supabase_anon_key") ??
      strField(obj, "anon_key") ??
      strField(obj, "anonKey"),
    supabaseMachineId:
      strField(obj, "supabaseMachineId") ?? strField(obj, "machine_id") ?? strField(obj, "machineId"),
    supabasePhoneToken: strField(obj, "supabasePhoneToken") ?? strField(obj, "phone_token"),
    email: strField(obj, "email"),
    password: strField(obj, "password"),
  };
}

/** Decode a standard or URL-safe base64 JSON blob. Returns null when it is not pairing JSON. */
export function decodePairPayload(encoded: string): ParsedPairingPayload | null {
  const trimmed = encoded.trim();
  if (!trimmed) return null;
  try {
    const b64 = trimmed.replace(/-/g, "+").replace(/_/g, "/");
    const padded = b64 + "=".repeat((4 - (b64.length % 4)) % 4);
    const bytes = toByteArray(padded);
    const json = new TextDecoder().decode(bytes);
    const obj = JSON.parse(json) as unknown;
    if (!obj || typeof obj !== "object" || Array.isArray(obj)) return null;
    return payloadFromRecord(obj as Record<string, unknown>);
  } catch {
    return null;
  }
}

/**
 * Replace a `#pair=` blob (it embeds the phone password) with a short marker.
 * Leaves ordinary pairing links unchanged.
 */
export function redactPairingInput(raw: string): string {
  const text = raw.trim();
  if (/[#?&]pair=/i.test(text)) {
    try {
      const normalized = text.replace(/^taskmaster:\/\//i, "https://taskmaster.local/");
      const parsed = new URL(normalized);
      const path = parsed.pathname && parsed.pathname !== "/" ? parsed.pathname : "";
      return `${parsed.origin}${path}#pair=…`;
    } catch {
      return "Supabase pairing link";
    }
  }
  if (text.startsWith("{")) {
    try {
      const obj = JSON.parse(text) as Record<string, unknown>;
      if (obj && (typeof obj.password === "string" || typeof obj.anonKey === "string" || typeof obj.anon_key === "string")) {
        return "Supabase pairing details received";
      }
    } catch {
      return text;
    }
  }
  return raw;
}

/**
 * Parse a Taskmaster pairing link or QR payload in any supported format:
 * - `taskmaster://pair#url=...&code=...&tailscale=...&name=...&role=oracle-vm`
 * - `http://100.x.y.z:8737/pair#code=ABCD-1234`
 * - `http://<laptop>/phone#pair=<base64url JSON>` from Supabase Cloud Relay
 * - Raw JSON exported by `deploy/oracle-arm/setup-oracle-vm.sh` or `POST /api/connect/supabase/pair`
 */
export function parsePairingUri(raw: string): ParsedPairingPayload | null {
  const text = raw.trim();
  if (!text) return null;

  if (text.startsWith("{")) {
    try {
      const obj = JSON.parse(text) as unknown;
      if (!obj || typeof obj !== "object" || Array.isArray(obj)) return null;
      return payloadFromRecord(obj as Record<string, unknown>);
    } catch {
      return null;
    }
  }

  try {
    const normalized = text.replace(/^taskmaster:\/\//i, "https://taskmaster.local/");
    const parsed = new URL(normalized);
    const fragment = parsed.hash.replace(/^#/, "");
    const params = new URLSearchParams(fragment || parsed.search.replace(/^\?/, ""));

    const pairRaw = /(?:^|&)pair=([^&]*)/.exec(fragment)?.[1];
    let pairEncoded = "";
    if (pairRaw) {
      try {
        pairEncoded = decodeURIComponent(pairRaw);
      } catch {
        pairEncoded = pairRaw;
      }
    }
    const embedded = decodePairPayload(pairEncoded);
    const explicitUrl = params.get("url") ?? params.get("direct");
    const explicitTailscale = params.get("tailscale") ?? params.get("ts");
    const code = params.get("code") ?? embedded?.code ?? undefined;
    const token = params.get("token") ?? embedded?.token ?? undefined;
    const name = params.get("name") ?? embedded?.name ?? undefined;
    const roleParam = params.get("role");
    const role: MachineRole | undefined =
      roleParam === "oracle-vm" || roleParam === "vmware" || roleParam === "laptop" || roleParam === "workstation"
        ? roleParam
        : embedded?.role;

    let directUrl = explicitUrl ? normalizeBaseUrl(explicitUrl) : embedded?.directUrl;
    let tailscaleUrl = explicitTailscale ? normalizeBaseUrl(explicitTailscale) : embedded?.tailscaleUrl;

    if (!text.toLowerCase().startsWith("taskmaster://")) {
      const origin = normalizeBaseUrl(parsed.origin);
      if (isTailscaleHost(origin)) {
        tailscaleUrl = tailscaleUrl ?? origin;
      } else if (!origin.endsWith(".supabase.co")) {
        directUrl = directUrl ?? origin;
      }
    }

    if (directUrl && !tailscaleUrl && isTailscaleHost(directUrl)) {
      tailscaleUrl = directUrl;
      directUrl = undefined;
    }

    const road = readRoad(params.get("link"), params.get("relay"), params.get("near"));
    return {
      directUrl,
      tailscaleUrl,
      road,
      cloudId: road && params.get("machine") ? params.get("machine")! : undefined,
      code,
      token,
      name,
      role,
      supabaseUrl: embedded?.supabaseUrl ?? params.get("supabase_url") ?? undefined,
      supabaseAnonKey: embedded?.supabaseAnonKey ?? params.get("anon_key") ?? undefined,
      supabaseMachineId: embedded?.supabaseMachineId ?? params.get("machine_id") ?? undefined,
      supabasePhoneToken: embedded?.supabasePhoneToken ?? params.get("phone_token") ?? undefined,
      email: embedded?.email,
      password: embedded?.password,
    };
  } catch {
    return null;
  }
}

const SESSION_REFRESH_SKEW_MS = 60_000;
const refreshInflight = new Map<string, Promise<SupabasePhoneSession>>();

export function supabaseSessionStale(expiresAt?: string, now = Date.now()): boolean {
  if (!expiresAt) return true;
  const at = Date.parse(expiresAt);
  if (Number.isNaN(at)) return true;
  return at - now <= SESSION_REFRESH_SKEW_MS;
}

function authErrorMessage(data: unknown, fallback: string): string {
  if (!data || typeof data !== "object") return fallback;
  const rec = data as Record<string, unknown>;
  const candidate = [rec.message, rec.error_description, rec.msg, rec.error].find(
    (value) => typeof value === "string" && value.trim().length > 0 && value.length < 180
  );
  if (typeof candidate !== "string") return fallback;
  if (/eyJ[a-zA-Z0-9_-]{10,}|sb_(secret|publishable)_|bearer\s+/i.test(candidate)) return fallback;
  return candidate;
}

async function sessionFromAuthResponse(res: Response, fallback: string): Promise<SupabasePhoneSession> {
  let data: Record<string, unknown> = {};
  try {
    data = (await res.json()) as Record<string, unknown>;
  } catch {
    data = {};
  }
  const accessToken = typeof data.access_token === "string" ? data.access_token : "";
  const refreshToken = typeof data.refresh_token === "string" ? data.refresh_token : "";
  if (!res.ok || !accessToken || !refreshToken) {
    throw new Error(authErrorMessage(data, fallback));
  }
  const expiresIn = typeof data.expires_in === "number" && data.expires_in > 0 ? data.expires_in : 3600;
  return {
    accessToken,
    refreshToken,
    expiresAt: new Date(Date.now() + expiresIn * 1000).toISOString(),
  };
}

/** Sign the phone in with the one-time email and password from a Cloud Relay link. */
export async function signInSupabasePhone(
  args: {
    supabaseUrl: string;
    anonKey: string;
    email: string;
    password: string;
  },
  fetchImpl: typeof fetch = fetch
): Promise<SupabasePhoneSession> {
  const base = normalizeBaseUrl(args.supabaseUrl);
  const res = await fetchImpl(`${base}/auth/v1/token?grant_type=password`, {
    method: "POST",
    headers: {
      ...supabaseAuthHeaders(args.anonKey),
      "Content-Type": "application/json",
    },
    body: JSON.stringify({ email: args.email, password: args.password }),
  });
  return sessionFromAuthResponse(res, "Could not sign in to Supabase.");
}

/** Exchange a stored refresh token for a new access token. Shares one request per token. */
export async function refreshSupabaseSession(
  args: {
    supabaseUrl: string;
    anonKey: string;
    refreshToken: string;
  },
  fetchImpl: typeof fetch = fetch
): Promise<SupabasePhoneSession> {
  const key = `${normalizeBaseUrl(args.supabaseUrl)}|${args.refreshToken}`;
  const pending = refreshInflight.get(key);
  if (pending) return pending;
  const request = (async () => {
    const base = normalizeBaseUrl(args.supabaseUrl);
    const res = await fetchImpl(`${base}/auth/v1/token?grant_type=refresh_token`, {
      method: "POST",
      headers: {
        ...supabaseAuthHeaders(args.anonKey),
        "Content-Type": "application/json",
      },
      body: JSON.stringify({ refresh_token: args.refreshToken }),
    });
    return sessionFromAuthResponse(res, "Could not refresh the Supabase session.");
  })().finally(() => {
    refreshInflight.delete(key);
  });
  refreshInflight.set(key, request);
  return request;
}

/** Redeem the one-time code so row-level security lets this signed-in phone read the laptop. */
export async function claimPhonePairing(
  args: {
    supabaseUrl: string;
    anonKey: string;
    accessToken: string;
    machineId: string;
    code: string;
    label?: string;
  },
  fetchImpl: typeof fetch = fetch
): Promise<void> {
  const base = normalizeBaseUrl(args.supabaseUrl);
  const res = await fetchImpl(`${base}/rest/v1/rpc/claim_phone_pairing`, {
    method: "POST",
    headers: {
      ...supabaseAuthHeaders(args.anonKey, args.accessToken),
      "Content-Type": "application/json",
    },
    body: JSON.stringify({
      p_machine_id: args.machineId,
      p_code: args.code,
      p_label: args.label?.trim() || "Taskmaster Mobile",
    }),
  });
  if (!res.ok) {
    let data: unknown = null;
    try {
      data = await res.json();
    } catch {
      data = null;
    }
    throw new Error(authErrorMessage(data, `Could not claim the phone pairing (${res.status}).`));
  }
}

export function applySupabaseSession(
  machine: MachineProfile,
  session: SupabasePhoneSession
): MachineProfile {
  return {
    ...machine,
    supabasePhoneToken: session.accessToken,
    supabaseRefreshToken: session.refreshToken,
    supabaseTokenExpiresAt: session.expiresAt,
  };
}

/**
 * Refresh the phone session when the access token is missing or near expiry.
 * Leaves the profile unchanged when there is no refresh token.
 */
export async function ensureSupabaseSession(
  machine: MachineProfile,
  fetchImpl: typeof fetch = fetch
): Promise<MachineProfile> {
  if (!machine.supabaseUrl || !machine.supabaseAnonKey) return machine;
  const needsRefresh =
    !machine.supabasePhoneToken || supabaseSessionStale(machine.supabaseTokenExpiresAt);
  if (!needsRefresh || !machine.supabaseRefreshToken) return machine;
  try {
    const session = await refreshSupabaseSession(
      {
        supabaseUrl: machine.supabaseUrl,
        anonKey: machine.supabaseAnonKey,
        refreshToken: machine.supabaseRefreshToken,
      },
      fetchImpl
    );
    return applySupabaseSession(machine, session);
  } catch {
    return machine;
  }
}

export interface ProbeResult {
  tier: TransportTier;
  activeEndpoint?: string;
  latencyMs?: number;
  online: boolean;
}

export async function probeDirectEndpoint(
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

/** The longest a phone waits to be let through from another network before the cloud is used meanwhile. */
const ROAD_MS = 9000;
const ROAD_BESIDE_CLOUD_MS = 2500;

/** Whether the phone's own road leads to the computer now. The way keeps being looked for after this gives up. */
export async function probeRoad(
  road: PhoneRoad | undefined,
  timeoutMs = ROAD_MS,
  fetchImpl: typeof fetch = fetch
): Promise<{ endpoint: string; latencyMs: number } | null> {
  const base = await openRoad(road);
  const found = base ? await probeDirectEndpoint(base, timeoutMs, fetchImpl) : null;
  return found && road ? { endpoint: roadEndpoint(road), latencyMs: found.latencyMs } : null;
}

/**
 * Asks a computer that was reached where else it can be found, so the phone still finds it after either
 * has moved to another network. `null` when the person turned that off there, nothing when it did not say.
 */
export async function learnRoad(
  machine: MachineProfile,
  endpoint: string | undefined,
  fetchImpl: typeof fetch = fetch
): Promise<PhoneRoad | null | undefined> {
  const base = roadBase(endpoint) ?? (endpoint && /^https?:/.test(endpoint) ? endpoint : undefined);
  if (!base || !machine.token) return undefined;
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 3000);
  try {
    const res = await fetchImpl(`${base}/api/connect`, { headers: { Authorization: `Bearer ${machine.token}` }, signal: controller.signal });
    if (!res.ok) return undefined;
    const { anywhere } = (await res.json()) as { anywhere?: { on?: boolean; address?: { id?: string; relay?: string; near?: string[] } | null } };
    if (!anywhere) return undefined;
    if (!anywhere.on) return null;
    return readRoad(anywhere.address?.id, anywhere.address?.relay, anywhere.address?.near);
  } catch {
    return undefined;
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
  const candidates = [machine.directUrl, machine.tailscaleUrl]
    .filter((u): u is string => Boolean(u && u.trim()))
    .map(normalizeBaseUrl);
  // The straight road is the faster one and carries more, so it wins when both are open. Both are tried at once.
  const direct = Promise.all(candidates.map((url) => probeDirectEndpoint(url, 1800, fetchImpl)))
    .then((found) => found.filter((r): r is { endpoint: string; latencyMs: number } => r !== null).sort((a, b) => a.latencyMs - b.latencyMs)[0]);
  const cloud = Boolean(machine.supabaseUrl && machine.supabaseAnonKey && machine.supabaseMachineId);
  const own = machine.road ? probeRoad(machine.road, cloud ? ROAD_BESIDE_CLOUD_MS : ROAD_MS, fetchImpl) : Promise.resolve(null);
  if (machine.token && (candidates.length || machine.road)) {
    const near = (await direct) ?? (await own);
    if (near) return { tier: "direct", activeEndpoint: near.endpoint, latencyMs: near.latencyMs, online: true };
  }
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
        const body = (await res.json()) as unknown;
        const rows = Array.isArray(body) ? (body as Array<{ online?: boolean }>) : [];
        // An empty 200 is what row-level security returns before the phone claims the laptop.
        // That is not a connected relay.
        const isOnline = rows.length > 0 && rows[0]?.online !== false;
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

  const fastest = (await direct) ?? (await own);
  if (fastest) {
    return { tier: "direct", activeEndpoint: fastest.endpoint, latencyMs: fastest.latencyMs, online: true };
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

/** One computer is one entry with both of its roads. Older versions kept the direct road as a second computer. */
export function joinRoutes(machines: MachineProfile[]): MachineProfile[] {
  const byId = new Map(machines.map((m) => [m.id, m]));
  return machines.flatMap((m) => {
    if (m.id.endsWith("-direct") && byId.get(m.id.slice(0, -7))?.supabaseMachineId) return [];
    const near = m.supabaseMachineId && !m.token ? byId.get(m.id + "-direct") : undefined;
    return [near?.token ? { ...m, token: near.token, directUrl: near.directUrl, tailscaleUrl: near.tailscaleUrl ?? m.tailscaleUrl, activeProject: m.activeProject ?? near.activeProject } : m];
  });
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
  const targetVm = machines.find(m => m.online && m.role === "oracle-vm")
    ?? machines.find(m => m.online && m.role === "vmware");
  if (!targetVm) return null;
  return {
    fromMachine: activeMachine,
    targetVm,
    message: `${activeMachine.name} went offline. Switch to ${targetVm.name}? Running tasks stay on ${activeMachine.name}.`,
  };
}

// Only accept one-time offers. Never import a bearer token from a camera frame.
export function scanOffer(raw: string): ParsedPairingPayload | null {
  if (raw.length > 8192) return null;
  const offer = parsePairingUri(raw);
  if (!offer?.code?.trim() || offer.token || offer.supabasePhoneToken) return null;
  if (offer.supabaseUrl) {
    if (!/^https:\/\/[a-z0-9.-]+(:\d+)?\/?$/i.test(offer.supabaseUrl) ||
        !offer.email || !offer.password || !offer.supabaseAnonKey || !offer.supabaseMachineId) return null;
    // A hosted phone page is not a daemon.
    // Only the distinct direct offer can be sent to the HTTPS route.
    // Never forward the relay password, claim code or session to the web host.
    let alternate: ParsedPairingPayload["alternate"];
    try {
      const params = new URLSearchParams(new URL(raw).hash.slice(1));
      const route = params.get("https");
      const code = params.get("device");
      if (route && code && code !== offer.code && /^https:\/\/[a-z0-9.-]+(:\d+)?$/i.test(route))
        alternate = { url: new URL(route).origin, code };
    } catch { /* Standalone JSON offers have no URL fragment. */ }
    return { ...offer, alternate, directUrl: undefined, tailscaleUrl: undefined };
  }
  if (offer.road && /^taskmaster:\/\/pair#/i.test(raw)) return { ...offer, directUrl: undefined, tailscaleUrl: undefined };
  if (!/^https?:\/\/[^/?#@]+\/pair#code=[^&]+$/i.test(raw)) return null;
  return offer;
}
