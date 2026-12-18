import type { ComputerSessionSummary } from "../types";

const priority = (status: string) =>
  status === "needs_human" ? 3 : status === "running" ? 2 : status === "paused" ? 1 : 0;

// One pass per changed snapshot, shared by every directory row.
export function botActivity(sessions: ComputerSessionSummary[]) {
  const latest = new Map<string, ComputerSessionSummary>();
  for (const session of sessions) {
    const id = session.bot_id || "taskmaster-pa";
    const old = latest.get(id);
    if (!old || priority(session.status) > priority(old.status) ||
        (priority(session.status) === priority(old.status) && session.created_at > old.created_at)) {
      latest.set(id, session);
    }
  }
  return latest;
}
