import type { FeedbackCheckItem, FeedbackContextItem } from "../api";

export interface RunDraftState {
  text: string;
  feedback: FeedbackContextItem[];
  clientId: string;
}

const DRAFT_KEY_PREFIX = "tm:run-draft:v1:";

export function newFeedbackClientId(): string {
  return `fb-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
}

export function readRunDraft(runId: string): RunDraftState {
  try {
    const raw = window.localStorage.getItem(DRAFT_KEY_PREFIX + runId);
    if (!raw) return { text: "", feedback: [], clientId: newFeedbackClientId() };
    const parsed = JSON.parse(raw) as Partial<RunDraftState>;
    return {
      text: typeof parsed.text === "string" ? parsed.text : "",
      feedback: Array.isArray(parsed.feedback) ? parsed.feedback : [],
      clientId: typeof parsed.clientId === "string" && parsed.clientId ? parsed.clientId : newFeedbackClientId(),
    };
  } catch {
    return { text: "", feedback: [], clientId: newFeedbackClientId() };
  }
}

export function writeRunDraft(runId: string, state: RunDraftState): void {
  try {
    if (!state.text.trim() && state.feedback.length === 0) {
      window.localStorage.removeItem(DRAFT_KEY_PREFIX + runId);
    } else {
      window.localStorage.setItem(DRAFT_KEY_PREFIX + runId, JSON.stringify(state));
    }
  } catch {
    // Ignore storage quota issues.
  }
}

export function clearRunDraft(runId: string): void {
  try {
    window.localStorage.removeItem(DRAFT_KEY_PREFIX + runId);
  } catch {
    // Ignore storage issues.
  }
}

export function feedbackChipSummary(item: FeedbackContextItem): {
  semKind: "agent" | "file" | "runtime";
  variant: "diff" | "terminal" | "preview" | "agent";
  label: string;
  meta?: string;
} {
  switch (item.kind) {
    case "diff": {
      const range =
        item.start_line && item.end_line && item.end_line > item.start_line
          ? `L${item.start_line}-${item.end_line}`
          : item.start_line
            ? `L${item.start_line}`
            : undefined;
      const rev = item.revision ? item.revision.slice(0, 7) : undefined;
      const meta = [range, item.side, rev].filter(Boolean).join(" · ") || undefined;
      return {
        semKind: "file",
        variant: "diff",
        label: item.path,
        meta,
      };
    }
    case "terminal": {
      const firstLine = item.excerpt
        .split("\n")
        .map((s) => s.trim())
        .find(Boolean) ?? "Terminal output";
      const clipped = firstLine.length > 42 ? `${firstLine.slice(0, 41)}…` : firstLine;
      const meta = item.redacted ? "redacted" : item.worker_id ?? undefined;
      return {
        semKind: "runtime",
        variant: "terminal",
        label: clipped,
        meta,
      };
    }
    case "preview": {
      const target = item.selector ? `${item.route} · ${item.selector}` : item.route;
      return {
        semKind: "runtime",
        variant: "preview",
        label: target,
        meta: item.viewport ?? undefined,
      };
    }
    case "subagent": {
      return {
        semKind: "agent",
        variant: "agent",
        label: item.label || item.agent_id,
        meta: "result",
      };
    }
  }
}

export function resolvedOwnerForItem(
  item: FeedbackContextItem,
  check: FeedbackCheckItem | undefined,
  fallbackTarget: string,
): string | null {
  if (item.kind === "diff" || item.kind === "preview") {
    if (item.owner && item.owner.trim()) return item.owner.trim();
  }
  if (check) {
    if (check.ambiguous) return null;
    if (check.owner) return check.owner;
  }
  return fallbackTarget || "master";
}
