import type { ComputerSessionSummary } from "../../mobile/src/types";
import {
  MAIN_BOT as SHARED_MAIN_BOT,
  botIdForSession,
  isWaitingSession,
} from "../../mobile/src/handoff";

export const MAIN_BOT = SHARED_MAIN_BOT;
export const botOf = (s: ComputerSessionSummary) => botIdForSession(s);
export const waiting = (s: ComputerSessionSummary) => isWaitingSession(s);

/** "just now", "4 min ago", "3 h ago", then a short date. */
export function ago(ms: number | null | undefined, now = Date.now()) {
  if (!ms) return "never";
  const s = Math.max(0, Math.round((now - ms) / 1000));
  if (s < 45) return "just now";
  if (s < 3600) return Math.round(s / 60) + " min ago";
  if (s < 86400) return Math.round(s / 3600) + " h ago";
  return new Date(ms).toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

export function statusWord(s: ComputerSessionSummary) {
  if (waiting(s)) return "Waiting for you";
  switch (s.status) {
    case "running":
      return "Working";
    case "done":
      return "Done";
    case "failed":
      return "Failed";
    case "cancelled":
      return "Stopped";
    case "paused":
      return "Paused";
    default:
      return s.status.replaceAll("_", " ");
  }
}

export function sessionLabel(s: ComputerSessionSummary) {
  if (s.status === "running" || waiting(s)) return statusWord(s);
  return statusWord(s) + " · " + ago(s.created_at * 1000);
}

/**
 * The conversation a session belongs to: every retained session that shares its
 * root, oldest first. Sessions ≤ 10, so the walk is bounded.
 */
export function threadOf(sessions: ComputerSessionSummary[], id: string) {
  const byId = new Map(sessions.map((s) => [s.id, s]));
  const root = (s: ComputerSessionSummary) => {
    let at = s;
    for (let hops = 0; at.parent_session_id && byId.has(at.parent_session_id) && hops < 50; hops++)
      at = byId.get(at.parent_session_id)!;
    return at.id;
  };
  const start = byId.get(id);
  if (!start) return [];
  const want = root(start);
  return sessions.filter((s) => root(s) === want).sort((a, b) => a.created_at - b.created_at);
}

/** Stands for the latest conversation of a bot, whichever that is by the time it can be shown. */
export const LATEST = "*";

/** The conversation to open for a bot: what needs the person or runs now, else what was last talked about. */
export function latestId(sessions: ComputerSessionSummary[], bot: string) {
  const mine = sessions.filter((s) => botOf(s) === bot);
  return (mine.find((s) => waiting(s) || s.status === "running") ?? mine[0])?.id ?? "";
}

/** For the edge of a row: "now", "4m", "3h", then a short date. */
export function shortAgo(ms: number, now = Date.now()) {
  const s = Math.max(0, Math.round((now - ms) / 1000));
  if (s < 60) return "now";
  if (s < 3600) return Math.round(s / 60) + "m";
  if (s < 86400) return Math.round(s / 3600) + "h";
  return new Date(ms).toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

/** One line on what a bot is at: its question, its step, or the last thing asked of it. */
export function lineOf(s: ComputerSessionSummary | undefined): string {
  if (!s) return "";
  if (waiting(s)) return s.handoff?.reason || "Waiting for you";
  if (s.status === "running") return s.job?.status_line || s.status_line || "Working…";
  if (s.status === "failed") return "Couldn’t finish: " + (s.title || s.task);
  return s.title || s.task;
}

/** What a person would call a chat: not a bot's own look round. */
export const isChat = (s: ComputerSessionSummary) => s.origin !== "checkin";

/** Runs one change on the computer at a time, and says how it went. */
export type Act = (fn: () => Promise<unknown>, success: string) => Promise<boolean>;
