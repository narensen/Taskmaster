import { ApiError, server, token } from "../../api";

export type WaitKind = "t3_thread" | "coding_run" | "bot_job" | string;

export type WaitStatus =
  | "waiting"
  | "finished"
  | "failed"
  | "needs_you"
  | "expired"
  | "cancelled"
  | "unreachable"
  | string;

export interface ComputerWait {
  id: string;
  bot_id: string;
  session_id?: string | null;
  kind: WaitKind;
  target_id: string;
  title: string;
  status: WaitStatus;
  last_state?: string | null;
  outcome?: string | null;
  created_at: number;
  last_checked_at?: number | null;
  deadline?: number | null;
  link?: string | null;
}

export function isOpenWait(wait: Pick<ComputerWait, "status">): boolean {
  return wait.status === "waiting" || wait.status === "unreachable" || wait.status === "needs_you";
}

/** Where the wait can be opened. The link came from another program, so only known kinds are followed. */
export function waitLink(wait: Pick<ComputerWait, "link">): string | null {
  const link = wait.link?.trim() ?? "";
  return /^((https?|t3|t3-thread):\/\/|\/(?!\/))/i.test(link) ? link : null;
}

export interface WaitsFetchResult {
  waits: ComputerWait[] | null;
  etag: string | null;
  notModified: boolean;
}

/**
 * Fetch active and recent waits from `/api/computer/waits` with ETag support.
 * Older daemons without this route return 404, which is treated as an empty list.
 */
export async function fetchComputerWaits(etag?: string | null): Promise<WaitsFetchResult> {
  const headers: Record<string, string> = {};
  const bearer = token();
  if (bearer) headers.authorization = `Bearer ${bearer}`;
  if (etag) headers["if-none-match"] = etag;

  let res: Response;
  try {
    res = await fetch(`${server()}/api/computer/waits`, { method: "GET", headers });
  } catch {
    throw new ApiError(0, "cannot reach the daemon");
  }

  if (res.status === 304) {
    return { waits: null, etag: res.headers.get("etag") ?? etag ?? null, notModified: true };
  }
  if (res.status === 404 || res.status === 405 || res.status === 501) {
    return { waits: [], etag: null, notModified: false };
  }
  const text = await res.text();
  const data = text ? (JSON.parse(text) as { waits?: ComputerWait[]; error?: string }) : null;
  if (!res.ok) {
    throw new ApiError(res.status, data?.error ?? `${res.status} ${res.statusText}`, data);
  }
  return {
    waits: Array.isArray(data?.waits) ? data.waits : [],
    etag: res.headers.get("etag"),
    notModified: false,
  };
}

/** Cancel a wait via `DELETE /api/computer/waits/{id}`. A 404 is treated as already gone. */
export async function cancelComputerWait(id: string): Promise<void> {
  const headers: Record<string, string> = {};
  const bearer = token();
  if (bearer) headers.authorization = `Bearer ${bearer}`;

  let res: Response;
  try {
    res = await fetch(`${server()}/api/computer/waits/${encodeURIComponent(id)}`, {
      method: "DELETE",
      headers,
    });
  } catch {
    throw new ApiError(0, "cannot reach the daemon");
  }

  if (res.status === 404 || res.status === 405 || res.status === 501) return;
  if (!res.ok) {
    const text = await res.text().catch(() => "");
    let message = `${res.status} ${res.statusText}`;
    if (text) {
      try {
        const parsed = JSON.parse(text) as { error?: string };
        if (parsed?.error) message = parsed.error;
      } catch {
        // Use HTTP status fallback.
      }
    }
    throw new ApiError(res.status, message);
  }
}
