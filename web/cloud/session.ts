import { parsePairingUri, supabaseAuthHeaders } from "../../mobile/src/store/machineLogic";
import { TaskmasterClient } from "../../mobile/src/transport/client";
import type { MachineProfile } from "../../mobile/src/types";

const key = "taskmaster.cloud.v1";
const origin = /^https:\/\/[a-z0-9-]+\.supabase\.co$/;
export function forget() {
  localStorage.removeItem(key);
  location.replace("/");
}
export function restore(): MachineProfile | null {
  try {
    const data: MachineProfile = JSON.parse(localStorage.getItem(key) || "null");
    if (data?.supabasePhoneToken && origin.test(data.supabaseUrl || "")) return data;
  } catch {
    /* allow a fresh pairing */
  }
  return null;
}

export function clientFor(profile: MachineProfile) {
  const request: typeof fetch = (input, init) => {
    const url = new URL(input instanceof Request ? input.url : input.toString());
    if (url.origin !== profile.supabaseUrl) throw Error("Unexpected relay address.");
    return fetch(input, { ...init, redirect: "error", cache: "no-store", credentials: "omit" });
  };
  return new TaskmasterClient(profile, request, request, (next) => {
    localStorage.setItem(key, JSON.stringify(next));
  });
}

export function parseLink(value: string) {
  const data = parsePairingUri(value);
  if (
    !data?.supabaseUrl ||
    !origin.test(data.supabaseUrl) ||
    !data.supabaseAnonKey?.startsWith("sb_publishable_") ||
    !data.supabaseMachineId ||
    !data.code ||
    !data.email ||
    !data.password
  )
    return null;
  const profile: MachineProfile = {
    id: data.supabaseMachineId,
    name: data.name || "Computer",
    role: "laptop",
    supabaseUrl: data.supabaseUrl,
    supabaseAnonKey: data.supabaseAnonKey,
    supabaseMachineId: data.supabaseMachineId,
    tier: "relay",
    online: false,
  };
  return {
    profile,
    credentials: { email: data.email, password: data.password, code: data.code, label: "Taskmaster Web" },
  };
}

export async function heartbeat(client: TaskmasterClient) {
  const p = client.profile;
  const response = await fetch(
    p.supabaseUrl +
      "/rest/v1/tm_machines?id=eq." +
      encodeURIComponent(p.id) +
      "&select=online,last_seen_at,name",
    {
      headers: supabaseAuthHeaders(p.supabaseAnonKey!, p.supabasePhoneToken),
      signal: AbortSignal.timeout(10000),
      redirect: "error",
      cache: "no-store",
    },
  );
  if (!response.ok) throw Error("Unable to verify relay access. Reconnect or pair again.");
  const [machine] = await response.json();
  if (!machine) throw Error("Access was revoked. Pair again from Devices.");
  return machine.online && Date.now() - Date.parse(machine.last_seen_at) < 90000;
}
