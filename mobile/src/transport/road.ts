import type { PhoneRoad } from "../types";

/**
 * The phone's own road to a computer, on the same Wi-Fi or from far away. The app opens it natively and
 * gives it a door on this phone (`http://127.0.0.1:<port>`), so everything that speaks HTTP can use it.
 * The door changes with every start of the app. Profiles therefore keep `road:<id>`, never the port,
 * and a request can never go to a port that something else holds by then.
 */
export type OpenRoad = (road: PhoneRoad) => Promise<string>;

/** How a computer is reached over it now: straight, or through a relay that cannot read it. */
export type RoadWay = "straight" | "relay";

const PREFIX = "road:";
let opener: OpenRoad | null = null;
let asker: ((id: string) => Promise<RoadWay | undefined>) | null = null;
const doors = new Map<string, string>();

export function provideRoad(open: OpenRoad | null, way: typeof asker = null): void {
  opener = open;
  asker = way;
  doors.clear();
}

export const roadEndpoint = (road: PhoneRoad): string => PREFIX + road.id;
export const isRoad = (endpoint: string | undefined): boolean => Boolean(endpoint?.startsWith(PREFIX));

/** The door that is open now, or nothing. */
export function roadBase(endpoint: string | undefined): string | undefined {
  return isRoad(endpoint) ? doors.get(endpoint!.slice(PREFIX.length)) : undefined;
}

/** Opens the door. The way to the computer itself is found when the first request goes through. */
export async function openRoad(road: PhoneRoad | undefined): Promise<string | undefined> {
  if (!road || !opener) return undefined;
  try {
    const base = await opener(road);
    doors.set(road.id, base);
    return base;
  } catch {
    return undefined;
  }
}

export async function roadWay(endpoint: string | undefined): Promise<RoadWay | undefined> {
  if (!isRoad(endpoint) || !asker) return undefined;
  return asker(endpoint!.slice(PREFIX.length)).catch(() => undefined);
}

/** What a pairing link or the computer says about itself. Nothing is believed that does not look like an address. */
export function readRoad(id: unknown, relay: unknown, near: unknown): PhoneRoad | undefined {
  if (typeof id !== "string" || !/^[0-9a-f]{64}$/.test(id)) return undefined;
  const list = Array.isArray(near) ? near : typeof near === "string" ? near.split(",") : [];
  return {
    id,
    relay: typeof relay === "string" && /^https:\/\/[a-z0-9.-]+(:\d+)?\/?$/i.test(relay) ? relay : undefined,
    near: list.filter((a): a is string => typeof a === "string" && /^(\d{1,3}(\.\d{1,3}){3}|\[[0-9a-f:]+\]):\d{1,5}$/i.test(a)).slice(0, 6),
  };
}
