import type { ComputerSession } from "./api";

/** True while a bot job's worker is still going (or paused on the user or provider quota). */
export function isLiveJob(turn: Pick<ComputerSession, "status">): boolean {
  return turn.status === "running" || turn.status === "needs_human" || turn.status === "paused";
}

export function fmtElapsed(secs: number): string {
  const s = Math.max(0, Math.floor(secs));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m ${s % 60}s`;
  return `${Math.floor(s / 3600)}h ${Math.floor((s % 3600) / 60)}m`;
}

function formatRetryAt(turn: ComputerSession): string | null {
  const reset = turn.limit?.reset?.trim();
  if (reset) return reset;
  const unix = turn.limit?.retry_at_unix;
  if (unix && Number.isFinite(unix) && unix > 0) {
    return new Date(unix * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  }
  return null;
}

/** Plain-text status line, mirroring the daemon's `bot_jobs::status_line` but ticking live. */
export function jobStatusLine(turn: ComputerSession, nowSecs: number): string {
  const actions = turn.steps.length;
  const tail = actions === 0 ? "" : actions === 1 ? ", 1 action" : `, ${actions} actions`;
  const elapsed = fmtElapsed(nowSecs - turn.created_at);
  switch (turn.status) {
    case "running":
      return `Working for ${elapsed}${tail}`;
    case "paused": {
      const retryAt = formatRetryAt(turn);
      return retryAt ? `Paused: provider quota, retrying at ${retryAt}` : "Paused: provider quota";
    }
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

const NATURAL_STEER_CUES = [
  "also ",
  "instead ",
  "skip ",
  "change ",
  "focus on ",
  "switch to ",
  "don't ",
  "do not ",
  "make sure ",
  "actually ",
];

/** Natural mid-task redirection instructions automatically steer the live worker. */
export function isNaturalSteer(text: string): boolean {
  const low = text.trim().toLowerCase();
  if (!low || low.endsWith("?")) return false;
  return NATURAL_STEER_CUES.some((cue) => low.startsWith(cue));
}
