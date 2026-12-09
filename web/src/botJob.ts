import type { ComputerSession } from "./api";

/** True while a bot job's worker is still going (or paused on the user). */
export function isLiveJob(turn: Pick<ComputerSession, "status">): boolean {
  return turn.status === "running" || turn.status === "needs_human";
}

export function fmtElapsed(secs: number): string {
  const s = Math.max(0, Math.floor(secs));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m ${s % 60}s`;
  return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
}

/** Plain-text status line, mirroring the daemon's `bot_jobs::status_line` but ticking live. */
export function jobStatusLine(turn: ComputerSession, nowSecs: number): string {
  const actions = turn.steps.length;
  const tail = actions === 0 ? "" : actions === 1 ? ", 1 action" : `, ${actions} actions`;
  const elapsed = fmtElapsed(nowSecs - turn.created_at);
  switch (turn.status) {
    case "running":
      return `Working for ${elapsed}${tail}`;
    case "needs_human":
      return `Waiting on you: ${turn.handoff?.reason || "needs your input"}`;
    case "done":
      return turn.job?.status_line || "Done";
    case "failed":
      return turn.error ? `Failed: ${turn.error.slice(0, 90)}` : "Failed";
    case "cancelled":
      return "Stopped";
    default:
      return turn.status;
  }
}

/** Latest checkpoint text, or a quiet placeholder before the first one. */
export function latestMilestone(turn: ComputerSession): string {
  const ms = turn.job?.milestones ?? [];
  return ms[ms.length - 1]?.text ?? "Getting started";
}

/** `/steer use the other account` in the composer steers instead of asking. */
export function parseSteerCommand(text: string): string | null {
  const m = /^\/steer\s+([\s\S]+)$/i.exec(text.trim());
  return m?.[1]?.trim() || null;
}
