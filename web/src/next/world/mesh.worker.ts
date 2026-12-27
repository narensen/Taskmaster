import type { BotShape } from "../store/types";
import { buildBlueprintRaw, type BlueprintInput, type RawBlueprint } from "./blueprintBuild";
import { buildIslandRaw, type RawIsland } from "./island";

/**
 * Off-main-thread geometry worker for islands (~50k tris) and Poisson-inflated characters (~46k tris).
 * Transfers raw TypedArray buffers back zero-copy so background pre-building never drops UI frames.
 */
export type MeshWorkerRequest =
  | { kind: "island"; reqId: number; shape: BotShape; accentHex: string; id: string; light: boolean }
  | { kind: "blueprint"; reqId: number; shape: BotShape; input: BlueprintInput };

export type MeshWorkerResponse =
  | { kind: "island"; reqId: number; ok: true; data: RawIsland }
  | { kind: "blueprint"; reqId: number; ok: true; data: RawBlueprint }
  | { kind: "island" | "blueprint"; reqId: number; ok: false; error: string };

const ctx = self as unknown as {
  onmessage: ((e: MessageEvent<MeshWorkerRequest>) => void) | null;
  postMessage: (msg: MeshWorkerResponse, transfer?: Transferable[]) => void;
};

ctx.onmessage = (e: MessageEvent<MeshWorkerRequest>) => {
  const msg = e.data;
  try {
    if (msg.kind === "island") {
      const data = buildIslandRaw(msg.shape, msg.accentHex, msg.id, msg.light);
      const transfer: Transferable[] = [
        data.land.position.buffer,
        data.land.normal.buffer,
        data.land.color.buffer,
        data.land.sway.buffer,
        data.land.index.buffer,
        data.drift.position.buffer,
        data.drift.normal.buffer,
        data.drift.color.buffer,
        data.drift.sway.buffer,
        data.drift.index.buffer,
      ];
      ctx.postMessage({ kind: "island", reqId: msg.reqId, ok: true, data }, transfer);
      return;
    }
    if (typeof OffscreenCanvas === "undefined" || typeof Path2D === "undefined") {
      ctx.postMessage({ kind: "blueprint", reqId: msg.reqId, ok: false, error: "OffscreenCanvas unavailable" });
      return;
    }
    const data = buildBlueprintRaw(msg.input);
    const transfer: Transferable[] = [];
    for (const p of data.parts) {
      transfer.push(p.mesh.position.buffer, p.mesh.normal.buffer, p.mesh.index.buffer);
    }
    ctx.postMessage({ kind: "blueprint", reqId: msg.reqId, ok: true, data }, transfer);
  } catch (err) {
    ctx.postMessage({ kind: msg.kind, reqId: msg.reqId, ok: false, error: String(err) });
  }
};
