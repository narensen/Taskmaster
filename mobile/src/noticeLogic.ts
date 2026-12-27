import type { MachineProfile } from "./types";

export interface Wish { on: boolean; said: boolean }

export interface NoticeState extends Wish {
  /** Android lets this app show notifications. */
  allowed: boolean;
  /** Android lets it run while the phone sleeps. */
  battery: boolean;
  /** At least one computer can be asked without the cloud. */
  reach: boolean;
}

export interface Followed {
  id: string;
  name: string;
  token: string;
  road?: { id: string; relay?: string | null; near: string[] };
  urls: string[];
}

/** The computers the phone can ask on its own: paired with a token, and with a way to reach them. */
export function followed(machines: Pick<MachineProfile, "id" | "name" | "token" | "road" | "directUrl" | "tailscaleUrl">[]): Followed[] {
  return machines.flatMap(({ id, name, token, road, directUrl, tailscaleUrl }) => {
    const urls = [directUrl, tailscaleUrl].filter((u): u is string => !!u).map((u) => u.replace(/\/+$/, ""));
    if (!token || (!road && !urls.length)) return [];
    return [{ id, name, token, urls, ...(road && { road: { id: road.id, relay: road.relay ?? null, near: road.near ?? [] } }) }];
  });
}
