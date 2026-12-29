import { call } from "../../api";
import type { LocalModel } from "../everyday/everydayApi";

export interface Place { path: string; name: string; free: number; total: number }
export interface MemoryStatus {
  on: boolean; declined: boolean; place: string; limit_gb: number; folders: string[]; files_left: number; trouble: string;
  model: string | null; suggested_model: string;
  places?: Place[];
  counts?: { chats: number; jobs: number; files: number; passages: number; read: number; bytes: number; oldest: number | null };
  full?: boolean;
  /** Why it cannot be reached, such as a drive that is not connected. */
  away?: string;
  fetching?: LocalModel["fetching"];
}
export interface MemoryHit { passage: number; item: number; kind: "chat" | "job" | "file"; source: string; bot_id: string; bot_name: string; title: string; at: number; text: string; sure: boolean }
type Change = { place: string; limit_gb: number } | { declined: true } | { off: true } | { add_folder: string } | { remove_folder: string };

// Moving a big memory to another drive takes a while.
export const longMemory = {
  status: () => call<MemoryStatus>("GET", "/api/memory/long"),
  change: (change: Change) => call<MemoryStatus>("POST", "/api/memory/long", change, 600_000),
  search: (q: string, kind: string, before?: number) => call<{ hits: MemoryHit[] }>("GET", `/api/memory/long/search?q=${encodeURIComponent(q)}&kind=${kind}${before ? `&before=${before}` : ""}`),
  item: (id: number) => call<{ item: MemoryHit; texts: string[] }>("GET", `/api/memory/long/items/${id}`),
  forget: (id: number) => call<{ forgotten: boolean }>("DELETE", `/api/memory/long/items/${id}`),
  forgetAll: () => call<MemoryStatus>("POST", "/api/memory/long/forget-all", { sure: true }, 600_000),
  fetchModel: () => call<unknown>("POST", "/api/memory/long/model", {}),
};
