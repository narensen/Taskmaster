import type { BotShape } from "../store/types";
import { blueprintInput, hasBlueprint, installBlueprint, prepare } from "./character";
import { buildIsland, islandFromRaw, type Built, type RawIsland } from "./island";
import type { RawBlueprint } from "./blueprintBuild";
import type { MeshWorkerRequest, MeshWorkerResponse } from "./mesh.worker";
import { LIGHT } from "./quality";

/**
 * Coordinates background geometry builds in `mesh.worker.ts` with automatic deduplication
 * and synchronous fallback when Web Workers or OffscreenCanvas are unavailable.
 */

/** One for each kind, so an island and the bot on it are built side by side. */
const WORKER_IDLE_MS = 15_000;
const workers = new Map<MeshWorkerRequest["kind"], Worker>();
const activeCounts = new Map<MeshWorkerRequest["kind"], number>();
const idleTimers = new Map<MeshWorkerRequest["kind"], number>();
// The phone app is one page with no files beside it (`tmHost` is set there), so it has no worker to load.
let workerBroken = "tmHost" in globalThis;
let blueprintWorkerBroken = false;
let nextReqId = 1;

const pending = new Map<number, { kind: MeshWorkerRequest["kind"]; resolve: (v: unknown) => void; reject: (err: unknown) => void }>();
const inflightIslands = new Map<string, Promise<Built>>();
const inflightBlueprints = new Map<BotShape, Promise<void>>();

/** Whether an island can be built without holding up the page. */
export function buildsAside(): boolean {
  return !workerBroken && typeof Worker !== "undefined";
}

function clearIdleTimer(kind: MeshWorkerRequest["kind"]) {
  const timer = idleTimers.get(kind);
  if (timer !== undefined) {
    clearTimeout(timer);
    idleTimers.delete(kind);
  }
}

function scheduleIdleTerminate(kind: MeshWorkerRequest["kind"]) {
  clearIdleTimer(kind);
  const timer = setTimeout(() => {
    idleTimers.delete(kind);
    if ((activeCounts.get(kind) ?? 0) > 0) return;
    const w = workers.get(kind);
    if (w) {
      w.terminate();
      workers.delete(kind);
    }
  }, WORKER_IDLE_MS) as unknown as number;
  idleTimers.set(kind, timer);
}

function getWorker(kind: MeshWorkerRequest["kind"]): Worker | null {
  if (!buildsAside()) return null;
  const there = workers.get(kind);
  if (there) return there;
  try {
    const w = new Worker(new URL("./mesh.worker.ts", import.meta.url), { type: "module" });
    w.onmessage = (e: MessageEvent<MeshWorkerResponse>) => {
      const msg = e.data;
      const slot = pending.get(msg.reqId);
      if (!slot) return;
      pending.delete(msg.reqId);
      const nextCount = Math.max(0, (activeCounts.get(slot.kind) ?? 1) - 1);
      activeCounts.set(slot.kind, nextCount);
      if (nextCount === 0) scheduleIdleTerminate(slot.kind);
      if (msg.ok) slot.resolve(msg.data);
      else slot.reject(new Error(msg.error));
    };
    w.onerror = (err) => {
      workerBroken = true;
      for (const k of idleTimers.keys()) clearIdleTimer(k);
      for (const each of workers.values()) each.terminate();
      workers.clear();
      activeCounts.clear();
      for (const slot of pending.values()) slot.reject(err);
      pending.clear();
    };
    workers.set(kind, w);
    return w;
  } catch {
    workerBroken = true;
    return null;
  }
}

function send<T>(req: MeshWorkerRequest): Promise<T> {
  const w = getWorker(req.kind);
  if (!w) return Promise.reject(new Error("worker unavailable"));
  clearIdleTimer(req.kind);
  activeCounts.set(req.kind, (activeCounts.get(req.kind) ?? 0) + 1);
  return new Promise<T>((resolve, reject) => {
    pending.set(req.reqId, {
      kind: req.kind,
      resolve: (v) => resolve(v as T),
      reject,
    });
    w.postMessage(req);
  });
}

/** Islands begun before the world itself was there to ask for them. */
const headStart = new Map<string, Promise<Built>>();

/** Begins the first island while the graphics card is still getting ready. */
export function begin(shape: BotShape, accentHex: string, id: string) {
  if (!buildsAside()) return;
  const key = `${id}|${shape}|${accentHex}`;
  if (headStart.has(key)) return;
  headStart.set(key, buildIslandAsync(shape, accentHex, id));
  void prepareBlueprintAsync(shape);
}

export function buildIslandAsync(shape: BotShape, accentHex: string, id: string): Promise<Built> {
  const key = `${id}|${shape}|${accentHex}`;
  const early = headStart.get(key);
  if (early) {
    headStart.delete(key);
    return early;
  }
  const hit = inflightIslands.get(key);
  if (hit) return hit;
  const p = send<RawIsland>({ kind: "island", reqId: nextReqId++, shape, accentHex, id, light: LIGHT })
    .then(islandFromRaw)
    .catch(() => buildIsland(shape, accentHex, id, LIGHT))
    .finally(() => {
      if (inflightIslands.get(key) === p) inflightIslands.delete(key);
    });
  inflightIslands.set(key, p);
  return p;
}

export function prepareBlueprintAsync(shape: BotShape): Promise<void> {
  if (hasBlueprint(shape)) return Promise.resolve();
  const hit = inflightBlueprints.get(shape);
  if (hit) return hit;
  if (blueprintWorkerBroken || typeof OffscreenCanvas === "undefined") {
    prepare(shape);
    return Promise.resolve();
  }
  const input = blueprintInput(shape, LIGHT);
  const p = send<RawBlueprint>({ kind: "blueprint", reqId: nextReqId++, shape, input })
    .then((raw) => {
      installBlueprint(shape, raw);
    })
    .catch(() => {
      blueprintWorkerBroken = true;
      prepare(shape);
    })
    .finally(() => {
      if (inflightBlueprints.get(shape) === p) inflightBlueprints.delete(shape);
    });
  inflightBlueprints.set(shape, p);
  return p;
}
