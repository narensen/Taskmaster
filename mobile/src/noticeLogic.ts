import type { MachineProfile } from "./types";

export interface Wish {
  on: boolean;
  said: boolean;
  /** A bot that needs a decision may ring this phone. Off until the person wants it. */
  calls: boolean;
}

/** What was kept, with what an older app did not know yet. */
export const wishOf = (kept: Partial<Wish>): Wish => ({ on: kept.on ?? true, said: kept.said ?? true, calls: kept.calls ?? false });

export interface NoticeState extends Wish {
  /** Android lets this app show notifications. */
  allowed: boolean;
  /** Android lets it run while the phone sleeps. */
  battery: boolean;
  /** Android lets a call fill a locked screen. Missing when this app cannot ring. */
  fullScreen?: boolean;
  /** At least one computer can be asked without the cloud. */
  reach: boolean;
  /** The app may use the microphone. */
  mic?: boolean;
  /** Data Saver leaves this app its line. */
  data?: boolean;
  /** Who made the phone, when that maker keeps a list of its own of apps that may run. No app can read that list. */
  maker?: string | null;
  /** What is still missing before a bot can reach this phone at any time, in the order it is asked for. */
  setup?: SetupStep[];
  /** Whether to ask for it now, as the app opens. */
  ask?: boolean;
}

export type SetupStep = "notify" | "mic" | "calls" | "screen" | "battery" | "data" | "maker";

/** What the person has settled about the setup before. */
export interface Settled {
  /** They went through it once. From then on their own switches count. */
  done?: boolean;
  /** They said "not now" at this time. */
  later?: number;
  /** They have seen the maker's page. */
  maker?: boolean;
}

export const LATER_MS = 20 * 3600_000;

export function setupSteps(now: Omit<NoticeState, "setup" | "ask">, settled: Settled): SetupStep[] {
  // Without a way to the computer nothing could come, and an older app cannot ring.
  if (!now.reach || now.fullScreen === undefined || (settled.done && !now.on)) return [];
  const calls = now.calls || !settled.done;
  const missing: [SetupStep, boolean][] = [
    ["notify", !now.allowed || !now.on],
    ["mic", calls && now.mic === false],
    ["calls", !now.calls && !settled.done],
    ["screen", calls && !now.fullScreen],
    ["battery", !now.battery],
    ["data", now.data === false],
    ["maker", Boolean(now.maker) && !settled.maker],
  ];
  return missing.flatMap(([step, open]) => (open ? [step] : []));
}

export const askNow = (steps: SetupStep[], settled: Settled, at: number) => steps.length > 0 && at - (settled.later ?? 0) > LATER_MS;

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
