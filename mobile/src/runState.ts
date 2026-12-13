import type { ApprovalItem, RunSummary } from "./types";

export function isArchived(run: RunSummary): boolean {
  return Boolean(run.flags?.archived);
}

export function isSnoozed(run: RunSummary, nowMs = Date.now()): boolean {
  const raw = run.flags?.snoozed_until;
  if (!raw) return false;
  const until = Date.parse(raw);
  return Number.isFinite(until) ? until > nowMs : true;
}

export function runProgressKey(run: RunSummary): string {
  const pages = run.pages ?? [];
  const passed = pages.filter((p) => p.state === "passed").length;
  const spend = typeof run.spent?.cost_usd === "number" ? run.spent.cost_usd.toFixed(2) : "";
  return `${run.id}|${run.active ? 1 : 0}|${run.needs_you ? 1 : 0}|${run.phase}|${passed}/${pages.length}|${spend}`;
}

export function runAction(run: RunSummary) {
  if (run.active) return run.cancelling ? null : "stop";
  if (run.phase === "done" || (run.phase === "failed" && !run.cancelled)) return null;
  if (run.phase === "awaiting_approval") return "approve";
  if (run.budget_guard?.active) return "budget";
  if (run.limit) return "retry";
  if (run.pending_approvals || run.blocked_agents?.length) return null;
  return "resume";
}

export function runStatus(run: RunSummary): string {
  const action = runAction(run);
  if (action === "budget") {
    return run.budget_guard?.sentence || run.state_reason || "Paused at the spending limit.";
  }
  if (action === "retry") {
    const reset = run.limit?.reset;
    const message = run.error || run.state_reason || "Paused at a provider limit.";
    return reset && !message.includes(reset) ? `${message} Resets ${reset}.` : message;
  }
  return run.state_reason || run.phase.replaceAll("_", " ");
}

export function switchRole(run: RunSummary): string {
  if (runAction(run) === "budget") return "worker";
  const role = run.limit?.role?.toLowerCase();
  return role && ["master", "mid", "worker", "reviewer", "verifier"].includes(role)
    ? role
    : "master";
}

export type Decision = { approval: ApprovalItem } | { run: RunSummary };

// One pass per new workspace snapshot. A tool approval already links to its run.
// Archived and actively snoozed runs stay out of Inbox until woken.
export function inboxItems(runs: RunSummary[], approvals: ApprovalItem[], nowMs = Date.now()): Decision[] {
  const linked = new Set(approvals.map((a) => a.run));
  const items: Decision[] = approvals.map((approval) => ({ approval }));
  for (const run of runs) {
    if (isArchived(run) || isSnoozed(run, nowMs)) continue;
    if (!linked.has(run.id) && (run.needs_you || runAction(run) === "budget")) {
      items.push({ run });
    }
  }
  return items;
}
