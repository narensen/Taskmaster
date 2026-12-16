import { useQuery } from "@tanstack/react-query";
import type { ComputerSessionSummary } from "./api";
import { fetchComputerSessions } from "./query";

export function useBotActivity() {
  return useQuery({
    queryKey: ["bots", "activity"],
    queryFn: () => fetchComputerSessions(),
    refetchInterval: 10_000,
    retry: false,
    gcTime: 0,
  });
}

export function sessionLink(s: ComputerSessionSummary) {
  return `/bots?${new URLSearchParams({ bot: s.bot_id || "taskmaster-pa", session: s.id })}`;
}

export function outcome(s: ComputerSessionSummary) {
  switch (s.status) {
    case "needs_human": return "Needs you";
    case "paused": return "Paused";
    case "running": return "Working";
    case "cancelled": return "Stopped";
    case "failed": return s.error?.startsWith("Goal unverified.") ? "Unverified" : "Failed";
    case "done": return s.verification?.verified === false ? "Unverified" : "Completed";
    default: return s.status;
  }
}
