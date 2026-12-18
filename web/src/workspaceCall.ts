import { call } from "./api";

export function workspaceCall<T>(path: string, body: unknown): Promise<T> {
  return call<T>("POST", path, body, path === "/api/workspace/handoff" ? 3_610_000 : 50_000);
}
