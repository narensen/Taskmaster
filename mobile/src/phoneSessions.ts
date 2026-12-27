import type { ComputerSessionSummary } from "./types";

/** Newest turns the page is given. A computer keeps far more, and the list crosses to the page on every poll. */
export const LISTED = 200;

const fields = [
  "id", "bot_id", "bot_name", "task", "title", "status", "created_at", "finished_at", "parent_session_id", "origin", "step_count",
  "harness", "model", "status_line", "error", "handoff", "final_reply", "job",
] as const;

/** One turn with what the page shows, and none of its steps, screenshots and tool output. */
export function phoneSession(s: ComputerSessionSummary): ComputerSessionSummary {
  const out: Record<string, unknown> = {};
  for (const f of fields) if (s[f] !== undefined && s[f] !== null) out[f] = s[f];
  return out as unknown as ComputerSessionSummary;
}

/** The newest turns, and every older one that still runs or waits for the person. */
export function phoneSessions(all: ComputerSessionSummary[]): ComputerSessionSummary[] {
  return all
    .filter((s) => s.origin !== "checkin")
    .sort((a, b) => b.created_at - a.created_at)
    .filter((s, i) => i < LISTED || s.status === "running" || s.status === "needs_human")
    .map(phoneSession);
}
