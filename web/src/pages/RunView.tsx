import "./RunView.css";
import { useNarrow } from "../shell/useNarrow";
// A run is a clean T3 Code-style activity thread: live headline on top, your prompt,
// Master with its Overall Plan, and each parallel Worker with click-to-inspect activity
// and accessed files. A toggleable side panel holds files, attempts, preview, and terminal.

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { AlertCircle, AlertTriangle, ArrowUp, Bookmark, Check, ChevronDown, Code2, FolderGit2, GitBranch, GitMerge, Link2, Loader2, Monitor, MonitorPlay, PanelRight, Paperclip, ShieldCheck, SquareTerminal, X } from "lucide-react";
import { Group, Panel, Separator, useDefaultLayout, usePanelRef } from "react-resizable-panels";
import {
  api,
  type DiffStats,
  type FeedbackCheckItem,
  type FeedbackContextItem,
  type PendingElicitation,
  type PreviewCapture,
  type PreviewView,
  type ReviewJob,
  type RunDetail,
} from "../api";
import { takeAttachments } from "../App";
import { setRunContext } from "../commands";
import { CancelControl, type ActiveWorkerItem } from "../components/CancelControl";
import { DictateButton } from "../components/DictateButton";
import { SemanticLink } from "../components/SemanticLink";
import { Composer, messageText, type ComposerHandle } from "../composer";
import { phaseLabel, usd } from "../format";
import { FilesPanel, LivePreview, MissionLens, ReviewLens, RunActionsPanel, RunComputerPanel, RunTerminalPane, TelemetryLens } from "../lazy";
import { emit, Sheet, toast, undoable, useOn, type Chip } from "../overlay";
import { Rich, looksLikePath, openRunInEditor, resolvedPath } from "../paths";
import { markRunSeen, prefs, rememberRun, setPrefs, usePrefs } from "../prefs";
import { useSettings } from "../query";
import { Link, navigate } from "../router";
import { setRunChrome } from "../shell/runChrome";
import { Problem } from "../ui";
import { ApprovalDock } from "../run/ApprovalDock";
import { AttemptsTab } from "../run/Diff";
import { Flow, FlowSkeleton, SubagentInspectContext, fileTarget } from "../run/Flow";
import { RunMarkdown } from "../run/RunMarkdown";
import { useRunInteractions } from "../run/InteractionCard";
import { BudgetGuardNotice, LimitNotice } from "../run/LimitNotice";
import { ElicitationPanel } from "../run/McpAppFrame";
import type { ReviewDiffMode } from "../run/ReviewLens";
import { RunMilestones } from "../run/RunMilestones";
import { SubagentInspector } from "../run/SubagentInspector";
import { SwarmLens, useWorkerBoard } from "../run/SwarmLens";
import { isAgentUnit, isComputerOrBrowserTool, turnSurfaces, useRun, useSurfaces, useTurns, type Surface } from "../run/model";
import {
  clearRunDraft,
  feedbackChipSummary,
  newFeedbackClientId,
  readRunDraft,
  resolvedOwnerForItem,
  writeRunDraft,
} from "../run/feedbackDraft";
import { PastTurn } from "../run/Turns";
import { SwitchProviders } from "../run/SwitchProviders";
import { ModePicker, useRunMode, type PickMode } from "../components/ModePicker";
import { AttachmentStrip, GoalStatus, permissionLabel, readStagedAttachments, type StagedAttachment } from "../components/RunOptions";
import { RsiPrompt } from "../components/RsiPrompt";
import { BrowserTab, TerminalTab } from "../run/Tabs";
import { useToolApprovals } from "../run/ToolApprovals";
import { WebSources } from "../run/WebSources";

import { morphName } from "./Gallery";

// Preserve existing links, including links in saved reports.
const views = [
  ["mission", "Plan"], ["stream", "Activity"], ["swarm", "Agents"],
  ["review", "Review"], ["telemetry", "Usage"],
] as const;
type Lens = (typeof views)[number][0];
type StreamFilter = "all" | "active" | "edits" | "issues";

const HISTORY_BATCH = 20;
const PANELS = ["changes", "files", "preview", "terminal", "attempts", "computer", "subagent"] as const;
type PanelTab = (typeof PANELS)[number];
const TAB_LABEL: Record<PanelTab, string> = {
  changes: "Changes",
  files: "Files",
  attempts: "Attempts",
  preview: "Preview",
  computer: "Computer",
  terminal: "Terminal",
  subagent: "Subagent",
};

function panelTab(saved: string | undefined, fallback: PanelTab = "files"): PanelTab {
  if (saved === "diff") return "changes";
  if (saved === "browser" || saved === "search") return "preview";
  if (saved && (PANELS as readonly string[]).includes(saved)) return saved as PanelTab;
  return fallback;
}

function readPanelOpenPref(runId: string): boolean | null {
  try {
    const raw = window.localStorage.getItem(`tm:run-panel-open:${runId}`);
    if (raw === "1") return true;
    if (raw === "0") return false;
  } catch {
    // Ignore storage issues.
  }
  return null;
}

function writePanelOpenPref(runId: string, open: boolean) {
  try {
    window.localStorage.setItem(`tm:run-panel-open:${runId}`, open ? "1" : "0");
  } catch {
    // Ignore storage issues.
  }
}

function typingTarget(target: EventTarget | null): boolean {
  const el = target instanceof Element ? target : null;
  return !!el?.closest("input, textarea, select, [contenteditable='true'], .xterm, [role='dialog']");
}

function noteTarget(chips: Chip[]): string {
  for (const c of chips) {
    if (c.kind === "agent") {
      if (c.value.startsWith("worker:")) return `page:${c.value.slice(7)}`;
      if (["master", "workers", "reviewer", "verifier"].includes(c.value)) return c.value;
    }
    if (c.kind === "page") return `page:${c.value}`;
  }
  for (const c of chips) {
    if (c.kind === "cite" && c.to) return c.to;
  }
  return "master";
}

function noteTargetLabel(to: string): string {
  if (to === "master") return "the master";
  if (to === "workers") return "all workers";
  if (to.startsWith("page:")) return `worker ${to.slice(5)}`;
  if (to.startsWith("unit:")) return `worker ${to.slice(5)}`;
  return to;
}

function ApprovalAsk({
  id,
  detail,
  composer,
  onDone,
  onOptimistic,
}: {
  id: string;
  detail: RunDetail;
  composer: React.RefObject<ComposerHandle | null>;
  onDone: () => void;
  onOptimistic: (change: Partial<RunDetail>) => void;
}) {
  const [reply, setReply] = useState("");
  const [busy, setBusy] = useState(false);
  const plan = detail.plan;
  const approve = async () => {
    setBusy(true);
    try {
      const draft = composer.current && !composer.current.isEmpty() ? messageText(composer.current.read()) : undefined;
      onOptimistic({ phase: "building", active: true });
      await api.approve(id, draft).catch((err) => {
        onOptimistic({ phase: detail.phase, active: detail.active });
        throw err;
      });
      composer.current?.clear();
      onDone();
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };
  const reject = async () => {
    setBusy(true);
    try {
      const prompt = reply.trim() ? `${detail.prompt ?? ""}\n\nThe person rejected the last plan: ${reply.trim()}`.trim() : undefined;
      await api.reject(id, prompt);
      setReply("");
      onDone();
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="flow-ask" data-testid="approval">
      <p className="flow-ask-line">
        <span>The master asks to build this plan.</span>
        <span className="flow-by">{plan ? `${plan.pages.length} pages` : "a plan"}</span>
      </p>
      <textarea rows={2} value={reply} placeholder="Write a note to plan again, or approve" onChange={(e) => setReply(e.target.value)} />
      <div className="flow-actions">
        <button type="button" disabled={busy} onClick={() => void reject()}>
          {reply.trim() ? "Reject with reply" : "Reject"}
        </button>
        <button type="button" className="primary" disabled={busy} onClick={() => void approve()}>
          Approve
        </button>
      </div>
    </div>
  );
}

/** The run's last review, once one was started from the composer's Review mode. */
function ReviewAsk({ id, started }: { id: string; started: number }) {
  const [job, setJob] = useState<ReviewJob | null>(null);
  const load = useCallback(async (reviewId: string) => {
    const next = await api.review(reviewId);
    setJob(next);
    return next;
  }, []);
  useEffect(() => {
    void api
      .reviews()
      .then((all) => all.find((r) => r.run === id))
      .then((last) => (last ? load(last.id) : undefined))
      .catch(() => undefined);
  }, [id, load, started]);
  useEffect(() => {
    if (job?.status !== "running") return;
    const t = setInterval(() => {
      if (document.visibilityState === "visible") void load(job.id).catch(() => undefined);
    }, 1500);
    return () => clearInterval(t);
  }, [job?.id, job?.status, load]);
  const confirmed = job?.report?.findings.filter((f) => f.outcome === "confirmed") ?? [];
  const running = job?.status === "running";
  if (!job) return null;
  return (
    <section className="flow-end" data-testid="review-card" aria-label="Code review">
      <header className="flow-role">
        <h2>Review</h2>
        <span className="flow-state">{running ? "reviewing" : job?.status === "done" ? "done" : job?.status === "failed" ? "failed" : "waiting"}</span>
      </header>
      <p className="flow-life">{running ? "One reviewer is reading the whole diff." : "Pick Review in the box below to review again."}</p>
      {running && (
        <div className="flow-actions">
          <button type="button" className="small" data-testid="review-cancel" onClick={() => void api.cancelReview(job.id).then(() => load(job.id))}>
            Cancel review
          </button>
        </div>
      )}
      {running && (
        <span className="sr-only" data-testid="review-running">
          Review in progress…
        </span>
      )}
      {job?.status === "failed" && (
        <>
          <p className="flow-fail" data-testid="review-error">
            Review failed: {job.error}
          </p>
          {job.error !== "cancelled" && (
            <RsiPrompt kind="review" review={job.id} error={job.error} compact />
          )}
        </>
      )}
      {job?.status === "done" && (
        <div data-testid="review-result">
          <p>{confirmed.length === 0 ? "No confirmed problems." : `${confirmed.length} confirmed problem${confirmed.length === 1 ? "" : "s"}.`}</p>
          {confirmed.length > 0 && (
            <ul className="flow-list">
              {confirmed.map((f, i) => (
                <li key={i}>
                  <span className="mono">
                    {f.file}:{f.line}
                  </span>{" "}
                  {f.failure}
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </section>
  );
}

function EndLine({
  detail,
  diffStats,
  onDiff,
  onPreview,
  onRetry,
  onLens,
  onFocusComposer,
}: {
  detail: RunDetail;
  diffStats: DiffStats | null;
  onDiff: () => void;
  onPreview: () => void;
  onRetry: () => void;
  onLens: (lens: Lens) => void;
  onFocusComposer: () => void;
}) {
  const [showAllFiles, setShowAllFiles] = useState(false);
  const ok = detail.phase === "done";
  const passed = detail.pages.filter((p) => p.state === "passed").length;
  const soloAgentRun = detail.pages.length === 1 && isAgentUnit(detail.pages[0]!.id);
  const word = detail.cancelled
    ? "Cancelled"
    : ok
      ? soloAgentRun
        ? "Completed"
        : detail.merged && detail.merge_commit
          ? `Merged into ${detail.base || "the project"}`
          : "Done"
      : "Failed";
  const report = detail.report;
  const takeaway = report?.takeaway?.trim() || detail.plan?.summary?.trim() || "";
  const files = report?.files ?? [];
  const visibleFiles = showAllFiles ? files : files.slice(0, 8);
  const checks = report?.checks ?? [];
  const pending = report?.pending ?? [];

  const handlePendingAction = (action?: string | null) => {
    if (action === "review") {
      onDiff();
    } else if (action === "preview") {
      onPreview();
    } else if (action === "ship") {
      window.dispatchEvent(new Event("taskmaster-open-server"));
    } else if (action === "swarm") {
      onLens("swarm");
    } else if (action === "stream" || action === "interaction") {
      onLens("stream");
    } else {
      onFocusComposer();
    }
  };

  const verifiedCount = checks.filter((c) => c.status === "passed").length;

  return (
    <section className="flow-end" data-testid="done-summary" aria-label="Run result">
      <header className="flow-role">
        <h2>{word}</h2>
        {!soloAgentRun && detail.pages.length > 0 && (
          <span className="flow-state">
            {passed} of {detail.pages.length} units passed
          </span>
        )}
        {diffStats && diffStats.total.files > 0 && (
          <span className="muted small mono">
            {diffStats.total.files} file{diffStats.total.files === 1 ? "" : "s"} · +{diffStats.total.added} -{diffStats.total.removed}
          </span>
        )}
      </header>

      {detail.limit && detail.error ? (
        <LimitNotice id={detail.id} limit={detail.limit} message={detail.error} onDone={onRetry} />
      ) : (
        detail.error && (
          <p className="flow-fail">
            <Rich text={detail.error} />
          </p>
        )
      )}

      {takeaway && (
        <div className="flow-summary-body" data-testid="done-takeaway">
          <h3 className="flow-tldr-label">Summary</h3>
          <RunMarkdown text={takeaway} />
        </div>
      )}

      {files.length > 0 && (
        <div className="flow-files-strip">
          {visibleFiles.map((file) => (
            <SemanticLink
              key={file}
              kind="file"
              variant="diff"
              label={file}
              className="flow-file-chip mono"
              onClick={onDiff}
              title={`Inspect ${file}`}
            />
          ))}
          {files.length > 8 && !showAllFiles && (
            <button type="button" className="link small" onClick={() => setShowAllFiles(true)}>
              +{files.length - 8} more
            </button>
          )}
        </div>
      )}

      {checks.length ? (
        <section className="run-checks" aria-label="Verification checks">
          <h3 data-testid="done-checks-meta">Checks · {verifiedCount} of {checks.length} passed</h3>
          <ul data-testid="done-checks">
            {checks.map((check, i) => (
              <li key={`${check.name}-${i}`}>
                <span>{check.name}</span>
                {check.duration_ms != null && <span className="muted mono">{(check.duration_ms / 1000).toFixed(1)}s</span>}
                <strong>{check.status === "timeout" ? "timed out" : check.status}</strong>
              </li>
            ))}
          </ul>
        </section>
      ) : (
        <p className="flow-life" data-testid="done-checks-meta">No check results recorded.</p>
      )}

      {pending.length > 0 ? (
        <div className="flow-pending-box" data-testid="done-pending" aria-label="Pending items">
          <div className="flow-pending-head">
            <AlertTriangle size={13} aria-hidden />
            <span>Pending &amp; next ({pending.length})</span>
          </div>
          <ul className="flow-pending-list">
            {pending.map((item, idx) => (
              <li key={`${item.kind}-${idx}`} className="flow-pending-item">
                <div className="flow-pending-copy">
                  <span className="flow-pending-title">{item.title}</span>
                  {item.detail && <span className="flow-pending-detail">{item.detail}</span>}
                </div>
                {item.action && (
                  <button type="button" className="ghost small" onClick={() => handlePendingAction(item.action)}>
                    {item.action === "review"
                      ? "Review"
                      : item.action === "preview"
                        ? "Preview"
                        : item.action === "ship"
                          ? "Ship"
                          : item.action === "swarm"
                            ? "Swarm"
                            : item.action === "followup"
                              ? "Run"
                              : "Open"}
                  </button>
                )}
              </li>
            ))}
          </ul>
        </div>
      ) : null}

      {detail.phase === "failed" && !detail.cancelled && !detail.limit && (
        <RsiPrompt kind="run" run={detail.id} error={detail.error ?? undefined} compact />
      )}

      <div className="flow-actions">
        {detail.phase === "failed" && !detail.cancelled && !detail.limit && (
          <button
            type="button"
            className="small"
            data-testid="failed-continue"
            title="Write a follow-up note to start the next turn with the fix"
            onClick={onFocusComposer}
          >
            Ask for a fix
          </button>
        )}
        <button type="button" className="primary small" data-testid="done-preview" onClick={onPreview}>
          <MonitorPlay size={13} aria-hidden /> Preview app
        </button>
        <button type="button" className="small" onClick={onDiff}>
          View diff
        </button>
      </div>
    </section>
  );
}

export function RunView({ id }: { id: string }) {
  const p = usePrefs();
  const data = useRun(id);
  const { detail, entries, ledger, notes } = data;
  useEffect(() => {
    if (detail) markRunSeen(detail);
  }, [detail]);
  const narrow = useNarrow();
  const composer = useRef<ComposerHandle>(null);
  const runRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const [pinned, setPinned] = useState(true);
  const pinnedRef = useRef(true);
  const followArmedRef = useRef(false);
  const lastScrollHeightRef = useRef(0);
  const lastScrollTopRef = useRef(0);
  const scrollRafRef = useRef(0);
  const scrollTouchYRef = useRef<number | null>(null);
  const restoringLensRef = useRef(false);
  const lensScrollRef = useRef<Map<string, number>>(new Map());
  const setFollow = useCallback((next: boolean) => {
    pinnedRef.current = next;
    setPinned((prev) => (prev === next ? prev : next));
  }, []);
  const cancelFollowFrame = useCallback(() => {
    if (scrollRafRef.current) cancelAnimationFrame(scrollRafRef.current);
    scrollRafRef.current = 0;
  }, []);
  const leaveFollow = useCallback(() => {
    const el = scrollRef.current;
    if (!el || el.scrollHeight <= el.clientHeight + 1) return;
    cancelFollowFrame();
    setFollow(false);
  }, [cancelFollowFrame, setFollow]);
  const scrollToLatest = useCallback(() => {
    cancelFollowFrame();
    const el = scrollRef.current;
    if (!el) return;
    lastScrollHeightRef.current = el.scrollHeight;
    el.scrollTop = el.scrollHeight;
    lastScrollTopRef.current = el.scrollTop;
  }, [cancelFollowFrame]);
  const settings = useSettings();
  const toolApprovals = useToolApprovals(id, detail?.pending_approvals, data.entries, () => void data.reload());
  const interactions = useRunInteractions(id, entries, !!detail?.active, () => void data.reload(), data.entriesVersion);
  const gh = useLoadGh();
  const [lens, setLens] = useState<Lens>(() => {
    const req = new URLSearchParams(window.location.search).get("lens");
    if (req === "mission" || req === "stream" || req === "swarm" || req === "review" || req === "telemetry") {
      return req;
    }
    return "stream";
  });
  const [streamFilter, setStreamFilter] = useState<StreamFilter>("all");
  const prevLensRef = useRef<Lens>(lens);
  const [focus, setFocus] = useState<string | null>(null);
  const [blown, setBlown] = useState<Set<string>>(() => new Set());
  const autoExpandedSoloRef = useRef<Set<string>>(new Set());
  const [sheet, setSheet] = useState(false);
  const sheetReturnToComposerRef = useRef(false);
  const [cite, setCite] = useState<{ x: number; y: number; text: string; to: string } | null>(null);
  const [citeNote, setCiteNote] = useState("");
  const [feedbackItems, setFeedbackItems] = useState<FeedbackContextItem[]>(() => readRunDraft(id).feedback);
  const [feedbackChecks, setFeedbackChecks] = useState<FeedbackCheckItem[]>([]);
  const [availableFeedbackWorkers, setAvailableFeedbackWorkers] = useState<string[]>([]);
  const draftTextRef = useRef<string>(readRunDraft(id).text);
  const composerChipsRef = useRef<Chip[]>([]);
  const composerAttachmentsRef = useRef<Chip[]>([]);
  const [draftClientId, setDraftClientId] = useState<string>(() => readRunDraft(id).clientId);
  const feedbackItemsRef = useRef<FeedbackContextItem[]>(feedbackItems);
  feedbackItemsRef.current = feedbackItems;
  const draftClientIdRef = useRef<string>(draftClientId);
  draftClientIdRef.current = draftClientId;
  const draftSaveTimerRef = useRef<number | null>(null);
  const cancelDraftPersist = useCallback(() => {
    if (draftSaveTimerRef.current !== null) {
      window.clearTimeout(draftSaveTimerRef.current);
      draftSaveTimerRef.current = null;
    }
  }, []);
  const scheduleDraftPersist = useCallback(
    (runId: string) => {
      cancelDraftPersist();
      draftSaveTimerRef.current = window.setTimeout(() => {
        draftSaveTimerRef.current = null;
        writeRunDraft(runId, {
          text: draftTextRef.current,
          feedback: feedbackItemsRef.current,
          clientId: draftClientIdRef.current,
        });
      }, 300);
    },
    [cancelDraftPersist],
  );
  const [sendingNote, setSendingNote] = useState(false);
  const [terminalWorker, setTerminalWorker] = useState<string | null>(null);
  const [selectedRepoId, setSelectedRepoId] = useState<string | null>(null);
  const [externalPreviewUrl, setExternalPreviewUrl] = useState<string | null>(null);
  const [bottomTerminalOpen, setBottomTerminalOpen] = useState<boolean>(() => {
    try {
      return sessionStorage.getItem(`taskmaster.run.${id}.bottomTerm`) === "1";
    } catch {
      return false;
    }
  });
  const [reviewDiffMode, setReviewDiffMode] = useState<ReviewDiffMode>("run");
  const [reviewTurn, setReviewTurn] = useState<number | null>(null);
  const [inspectedSubagentId, setInspectedSubagentId] = useState<string | null>(() => {
    const raw = new URLSearchParams(window.location.search).get("agent");
    return raw && !new URLSearchParams(window.location.search).has("entry") ? raw : null;
  });
  const dismissedSubagentsRef = useRef<Set<string>>(new Set());
  const seenSubagentsRef = useRef<Set<string>>(new Set());
  const [newAgentCount, setNewAgentCount] = useState(0);
  const [stagedFiles, setStagedFiles] = useState<StagedAttachment[]>([]);
  const followUpFileInput = useRef<HTMLInputElement>(null);
  const [editingNote, setEditingNote] = useState<{ id: string; text: string } | null>(null);
  const [stashText, setStashText] = useState<string | null>(() => {
    try {
      return localStorage.getItem(`taskmaster.stash.${id}`);
    } catch {
      return null;
    }
  });
  const [elicitations, setElicitations] = useState<PendingElicitation[]>([]);
  const loadElicitations = useCallback(() => {
    api
      .mcpElicitations(id)
      .then((res) => setElicitations(res.elicitations))
      .catch(() => {});
  }, [id]);
  useEffect(() => {
    loadElicitations();
    if (!detail?.active && elicitations.length === 0) return;
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") loadElicitations();
    }, 3000);
    return () => window.clearInterval(timer);
  }, [loadElicitations, detail?.phase, detail?.active, elicitations.length]);

  // Flush any pending debounced draft text before switching runs, reloading, or unmounting.
  useEffect(() => {
    const flushPendingDraft = () => {
      if (draftSaveTimerRef.current !== null) {
        window.clearTimeout(draftSaveTimerRef.current);
        draftSaveTimerRef.current = null;
        writeRunDraft(id, {
          text: draftTextRef.current,
          feedback: feedbackItemsRef.current,
          clientId: draftClientIdRef.current,
        });
      }
    };
    window.addEventListener("beforeunload", flushPendingDraft);
    window.addEventListener("pagehide", flushPendingDraft);
    return () => {
      window.removeEventListener("beforeunload", flushPendingDraft);
      window.removeEventListener("pagehide", flushPendingDraft);
      flushPendingDraft();
    };
  }, [id]);

  // Restore persisted draft (text + feedback chips + idempotency clientId) on run switch/reload.
  const restoredDraftRunRef = useRef<string | null>(null);
  useEffect(() => {
    const saved = readRunDraft(id);
    setFeedbackItems(saved.feedback);
    draftTextRef.current = saved.text;
    composerChipsRef.current = [];
    composerAttachmentsRef.current = [];
    setDraftClientId(saved.clientId);
    setFeedbackChecks([]);
    setStagedFiles([]);
    setEditingNote(null);
    setTerminalWorker(null);
    setSelectedRepoId(null);
    setExternalPreviewUrl(null);
    try {
      setBottomTerminalOpen(sessionStorage.getItem(`taskmaster.run.${id}.bottomTerm`) === "1");
    } catch {
      setBottomTerminalOpen(false);
    }
    dismissedSubagentsRef.current.clear();
    seenSubagentsRef.current.clear();
    setNewAgentCount(0);
    restoredDraftRunRef.current = null;
    const params = new URLSearchParams(window.location.search);
    const agentParam = !params.has("entry") ? params.get("agent") : null;
    setInspectedSubagentId(agentParam);
    try {
      setStashText(localStorage.getItem(`taskmaster.stash.${id}`));
    } catch {
      setStashText(null);
    }
  }, [id]);

  useEffect(() => {
    try {
      sessionStorage.setItem(`taskmaster.run.${id}.bottomTerm`, bottomTerminalOpen ? "1" : "0");
    } catch {
      /* ignore */
    }
  }, [id, bottomTerminalOpen]);

  useEffect(() => {
    const repos = detail?.multi_repo_task?.repos;
    if (!repos || repos.length === 0) {
      setSelectedRepoId(null);
      return;
    }
    setSelectedRepoId((cur) => (cur && repos.some((r) => r.id === cur) ? cur : repos[0]!.id));
  }, [detail?.multi_repo_task]);

  // Restore composer draft text, inline chips, and attachments on initial load AND across
  // desktop <-> narrow (320 px) viewport switches where the layout tree changes.
  useEffect(() => {
    if (!detail) return;
    const isInitial = restoredDraftRunRef.current !== id;
    restoredDraftRunRef.current = id;
    const savedText = isInitial ? readRunDraft(id).text || draftTextRef.current : draftTextRef.current;
    const savedChips = composerChipsRef.current;
    const savedAtts = composerAttachmentsRef.current;
    if (!savedText && savedChips.length === 0 && savedAtts.length === 0) return;
    const timer = window.setTimeout(() => {
      if (!composer.current) return;
      if (composer.current.isEmpty()) {
        if (savedText) composer.current.setText(savedText);
        if (savedAtts.length > 0) composer.current.attach(savedAtts);
        for (const c of savedChips) {
          composer.current.insert(c);
        }
      }
    }, 0);
    return () => window.clearTimeout(timer);
  }, [id, detail, narrow]);

  useEffect(() => {
    cancelDraftPersist();
    writeRunDraft(id, { text: draftTextRef.current, feedback: feedbackItems, clientId: draftClientId });
  }, [id, feedbackItems, draftClientId, cancelDraftPersist]);

  // Check owner routing, ambiguity, and stale diff anchors whenever attached feedback changes.
  useEffect(() => {
    if (!detail || feedbackItems.length === 0) {
      setFeedbackChecks([]);
      return;
    }
    let alive = true;
    const timer = window.setTimeout(() => {
      void api
        .checkFeedback(id, feedbackItems)
        .then((res) => {
          if (!alive) return;
          setFeedbackChecks(res.items);
          setAvailableFeedbackWorkers(res.available_workers);
        })
        .catch(() => {
          if (alive) setFeedbackChecks([]);
        });
    }, 80);
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, [id, detail, feedbackItems, detail?.phase, detail?.merge_commit]);

  const attachFeedback = useCallback((item: FeedbackContextItem, focusComposer = false) => {
    setFeedbackItems((prev) => {
      const dup = prev.some((p) => JSON.stringify(p) === JSON.stringify(item));
      return dup ? prev : [...prev, item];
    });
    if (focusComposer) {
      requestAnimationFrame(() => composer.current?.focus());
    }
  }, []);

  const handleDesignCapture = useCallback(
    (capture: PreviewCapture) => {
      attachFeedback(
        {
          kind: "preview",
          route: capture.path || "/",
          viewport: capture.viewport ?? undefined,
          selector: capture.selector || undefined,
          note: capture.note ?? undefined,
          owner: capture.owner || undefined,
          source_file: capture.source_file ?? undefined,
        },
        true,
      );
    },
    [attachFeedback],
  );

  const [panelOpen, setPanelOpenState] = useState<boolean>(() => {
    const params = new URLSearchParams(window.location.search);
    if (!params.has("entry") && params.get("agent")) return true;
    return false;
  });
  const isDirectAgent = detail?.mode === "agent";
  const setPanelOpen = useCallback(
    (next: boolean | ((v: boolean) => boolean)) => {
      setPanelOpenState((prev) => {
        const val = typeof next === "function" ? next(prev) : next;
        if (isDirectAgent) writePanelOpenPref(id, val);
        return val;
      });
    },
    [id, isDirectAgent],
  );
  const [removed, setRemoved] = useState<Set<string>>(() => new Set());
  const [tab, setTabState] = useState<PanelTab>(() => {
    const params = new URLSearchParams(window.location.search);
    if (!params.has("entry") && params.get("agent")) return "subagent";
    return panelTab(prefs().panelTab[id], "files");
  });
  const [fileOpen, setFileOpen] = useState<{ path: string; line?: number; n: number } | null>(null);
  const splitPanel = usePanelRef();
  const split = useDefaultLayout({ id: "taskmaster-run", storage: localStorage });
  const [reviewUnit, setReviewUnit] = useState<string | null>(null);
  const [diffStats, setDiffStats] = useState<DiffStats | null>(null);
  // Opening a file in one run should never steal space from the next one.
  // Keep tabs mounted once used so hiding the panel preserves local edits.
  const [panelReady, setPanelReady] = useState(false);
  const autoOpenedBuilderPreview = useRef<string | null>(null);
  const autoOpenedDirectPanel = useRef<string | null>(null);

  // In Direct Agent mode on desktop, restore saved open state (default open) beside the chat.
  useEffect(() => {
    if (!isDirectAgent || narrow) return;
    if (autoOpenedDirectPanel.current === id) return;
    autoOpenedDirectPanel.current = id;
    const savedOpen = readPanelOpenPref(id);
    if (savedOpen !== false) {
      setPanelOpenState(true);
      setPanelReady(true);
    }
    if (!prefs().panelTab[id] && !inspectedSubagentId) {
      setTabState("changes");
      setReviewDiffMode("turn");
    }
  }, [id, isDirectAgent, narrow, inspectedSubagentId]);

  useEffect(() => {
    if (narrow ? sheet : panelOpen) setPanelReady(true);
  }, [narrow, sheet, panelOpen]);
  useEffect(() => {
    if ((p.workspaceMode ?? "studio") !== "focused") return;
    if (autoOpenedBuilderPreview.current === id) return;
    if (prefs().panelTab[id]) return;
    const hasWebUi = Boolean(detail?.plan?.pages.some((pg) => pg.ui !== false && Boolean(pg.route)));
    if (!hasWebUi) return;
    autoOpenedBuilderPreview.current = id;
    setTabState("preview");
    setPanelReady(true);
    if (!narrow) setPanelOpen(true);
  }, [p.workspaceMode, id, detail?.plan, narrow, setPanelOpen]);
  const setTab = useCallback(
    (t: string) => {
      const next = panelTab(t, isDirectAgent ? "changes" : "files");
      setPanelReady(true);
      setTabState(next);
      if (next !== "subagent") {
        setPrefs((p) => ({ panelTab: { ...p.panelTab, [id]: next } }));
      }
    },
    [id, isDirectAgent],
  );

  const closeNarrowSheet = useCallback(() => {
    setSheet(false);
    requestAnimationFrame(() => composer.current?.focus());
  }, []);

  const syncAgentUrlParam = useCallback((agentId: string | null) => {
    const url = new URL(window.location.href);
    if (agentId) url.searchParams.set("agent", agentId);
    else url.searchParams.delete("agent");
    window.history.replaceState(null, "", url.pathname + url.search + url.hash);
  }, []);

  const inspectSubagent = useCallback(
    (agentId: string) => {
      dismissedSubagentsRef.current.delete(agentId);
      setInspectedSubagentId(agentId);
      syncAgentUrlParam(agentId);
      setNewAgentCount(0);
      setTabState("subagent");
      setPanelReady(true);
      if (narrow) {
        sheetReturnToComposerRef.current = true;
        setSheet(true);
      } else {
        setPanelOpen(true);
      }
    },
    [narrow, setPanelOpen, syncAgentUrlParam],
  );

  const closeSubagentInspector = useCallback(() => {
    if (inspectedSubagentId) {
      dismissedSubagentsRef.current.add(inspectedSubagentId);
    }
    setInspectedSubagentId(null);
    syncAgentUrlParam(null);
    if (narrow) {
      closeNarrowSheet();
    } else {
      const fallback = panelTab(prefs().panelTab[id], isDirectAgent ? "changes" : "files");
      setTabState(fallback === "subagent" ? (isDirectAgent ? "changes" : "files") : fallback);
    }
  }, [inspectedSubagentId, syncAgentUrlParam, narrow, closeNarrowSheet, id, isDirectAgent]);

  const shown = entries;
  const ledgerEntries = useMemo(() => ledger?.entries ?? [], [ledger]);
  // Each note on a finished run is a turn of its own; only the latest one is live.
  const turns = useTurns(shown, data.entriesVersion, data.events, detail, data.hasOlder);
  const current = turns[turns.length - 1]!;
  const turnLedger = useMemo(() => (current.at ? ledgerEntries.filter((e) => e.at >= current.at!) : ledgerEntries), [ledgerEntries, current.at]);
  const list = useSurfaces(detail, shown, turnLedger, data.entriesVersion, current.start);
  const pastSurfaces = useMemo(() => {
    const byId = new Map<string, Surface>();
    if (detail) {
      for (let i = 0; i < turns.length - 1; i++) {
        const t = turns[i]!;
        const until = turns[i + 1]?.at ?? null;
        for (const s of turnSurfaces(shown, t, detail, ledgerEntries, until)) {
          byId.set(s.id, s);
        }
      }
    }
    return byId;
  }, [detail, turns, shown, ledgerEntries]);

  const allSurfaces = useMemo(() => {
    if (pastSurfaces.size === 0) return list;
    const byId = new Map<string, Surface>(pastSurfaces);
    for (const s of list) byId.set(s.id, s);
    return [...byId.values()];
  }, [pastSurfaces, list]);

  // Raise Agents badge when a new subagent appears; never reopen a dismissed inspector or steal focus.
  useEffect(() => {
    const subs = allSurfaces.filter((s) => s.role === "subagent");
    if (seenSubagentsRef.current.size === 0) {
      for (const s of subs) seenSubagentsRef.current.add(s.id);
      return;
    }
    let added = 0;
    for (const s of subs) {
      if (!seenSubagentsRef.current.has(s.id)) {
        seenSubagentsRef.current.add(s.id);
        if (!dismissedSubagentsRef.current.has(s.id) && inspectedSubagentId !== s.id) {
          added += 1;
        }
      }
    }
    if (added > 0 && lens !== "swarm") {
      setNewAgentCount((c) => c + added);
    }
  }, [allSurfaces, inspectedSubagentId, lens]);

  const inspectedSurface = useMemo(
    () => (inspectedSubagentId ? allSurfaces.find((s) => s.id === inspectedSubagentId) ?? null : null),
    [allSurfaces, inspectedSubagentId],
  );
  useEffect(() => {
    const activeTurnWorkers = list.filter((s) => s.calls.length > 0 && s.role === "worker");
    const hasMaster = list.some((s) => s.id === "master" && s.calls.length > 0);
    if (!hasMaster && activeTurnWorkers.length === 1 && isAgentUnit(activeTurnWorkers[0]!.page)) {
      const soloId = activeTurnWorkers[0]!.id;
      const key = `${id}:${current.n}:${soloId}`;
      if (!autoExpandedSoloRef.current.has(key)) {
        autoExpandedSoloRef.current.add(key);
        setBlown((cur) => (cur.has(soloId) ? cur : new Set(cur).add(soloId)));
      }
    }
  }, [id, current.n, list]);
  const [runMode, setRunMode] = useRunMode();
  // Review is picked for the next send only; it is not remembered like the other modes.
  const [reviewPicked, setReviewPicked] = useState(false);
  const [reviewStarted, setReviewStarted] = useState(0);
  const filteredList = useMemo(() => {
    if (streamFilter === "all") return list;
    if (streamFilter === "active") return list.filter((s) => s.state === "working" || s.id === "master");
    if (streamFilter === "edits") return list.filter((s) => s.summary.editedFiles.length > 0 || s.id === "master");
    if (streamFilter === "issues") return list.filter((s) => s.state === "failed" || !!s.summary.error || s.id === "master");
    return list;
  }, [list, streamFilter]);
  const hasComputerTools = useMemo(
    () => list.some((s) => s.calls.some((c) => c.items.some((i) => i.t === "tool" && isComputerOrBrowserTool(i.name)))),
    [list],
  );
  const visiblePanels = useMemo<PanelTab[]>(() => {
    const base: PanelTab[] = isDirectAgent
      ? ["changes", "files", "preview", "terminal"]
      : ["files", "changes", "attempts", "preview", "terminal"];
    if (Boolean(detail?.computer_use) || hasComputerTools) base.push("computer");
    if (inspectedSubagentId) base.push("subagent");
    return base;
  }, [isDirectAgent, detail?.computer_use, hasComputerTools, inspectedSubagentId]);
  const activeWorkers = useMemo<ActiveWorkerItem[]>(
    () =>
      list
        .filter((s) => s.state === "working" && (s.page || s.role === "subagent"))
        .map((s) => ({
          id: s.id,
          page: s.role === "subagent" ? s.title : s.page!,
          label: s.title || s.page || "Subagent",
          headline: s.summary.headline || undefined,
        })),
    [list],
  );
  const workerBoard = useWorkerBoard(id, entries, data.entriesVersion, detail?.phase);
  const activeSwarmCount = workerBoard.active;
  const pages = detail?.plan?.pages.map((p) => p.id) ?? detail?.pages.map((p) => p.id) ?? [];
  const phase = detail?.phase;
  const pageStatesKey = detail?.pages.map((p) => `${p.id}:${p.state}:${p.repairs}`).join(",") ?? "";

  useEffect(() => {
    autoExpandedSoloRef.current.clear();
    setBlown(new Set());
  }, [id]);

  useEffect(() => {
    rememberRun(id);
    cancelFollowFrame();
    followArmedRef.current = false;
    lastScrollHeightRef.current = 0;
    lastScrollTopRef.current = 0;
    lensScrollRef.current.clear();
    setFollow(true);
  }, [id, cancelFollowFrame, setFollow]);

  // Smart auto-scroll: coalesce into one rAF, only while the stream is pinned and either
  // active or just settled, and re-check intent inside the frame so an explicit scroll up
  // is never overridden by a queued frame.
  useEffect(() => {
    if (detail?.active) followArmedRef.current = true;
    if (lens !== "stream" || !pinnedRef.current || !followArmedRef.current) return;
    if (scrollRafRef.current) return;
    scrollRafRef.current = requestAnimationFrame(() => {
      scrollRafRef.current = 0;
      if (lens !== "stream" || !pinnedRef.current) return;
      const el = scrollRef.current;
      if (!el) return;
      const h = el.scrollHeight;
      if (h !== lastScrollHeightRef.current) {
        lastScrollHeightRef.current = h;
        el.scrollTop = h;
        lastScrollTopRef.current = el.scrollTop;
      }
    });
  }, [lens, detail?.active, pinned, data.entriesVersion, list.length]);
  useEffect(
    () => () => {
      cancelFollowFrame();
      lastScrollHeightRef.current = 0;
    },
    [id, lens, cancelFollowFrame],
  );

  useEffect(() => {
    if (!detail?.branch) {
      setDiffStats(null);
      return;
    }
    let live = true;
    void api
      .diffStats(id)
      .then((stats) => {
        if (live) setDiffStats(stats);
      })
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [id, detail?.branch, phase, pageStatesKey]);

  const openPageDiff = useCallback(
    (page: string) => {
      setReviewUnit(page);
      setReviewDiffMode("worker");
      if (isDirectAgent) {
        setTab("changes");
        if (narrow) setSheet(true);
        else setPanelOpen(true);
      } else {
        setLens("review");
      }
    },
    [isDirectAgent, narrow, setPanelOpen, setTab],
  );

  const openTurnDiff = useCallback(
    (turnNum?: number) => {
      setReviewUnit(null);
      setReviewTurn(turnNum ?? current.n);
      setReviewDiffMode("turn");
      if (isDirectAgent) {
        setTab("changes");
        if (narrow) setSheet(true);
        else setPanelOpen(true);
      } else {
        setLens("review");
      }
    },
    [current.n, isDirectAgent, narrow, setPanelOpen, setTab],
  );

  const restartWorker = useCallback(
    async (page: string) => {
      try {
        const res = await api.restartWorker(id, page);
        data.reloadNotes();
        void data.reload();
        data.refollow();
        toast(res.mode === "restarted" ? "Restarting worker" : "Queued worker retry", page, 2500);
      } catch (err) {
        toast(err instanceof Error ? err.message : String(err));
      }
    },
    [id, data],
  );

  useEffect(() => {
    if (ledger?.totals) setRunChrome({ totals: ledger.totals });
    else if (detail) setRunChrome({ totals: detail.spent });
  }, [ledger, detail]);
  useEffect(() => () => setRunChrome(null), []);

  const focusAgent = useCallback((wanted: string) => {
    // A chip names a page; in a plan nothing shows in a browser, its agent is a unit.
    const other = wanted.startsWith("page:") ? `unit:${wanted.slice(5)}` : wanted;
    const agent = document.getElementById(`agent-${wanted}`) || !document.getElementById(`agent-${other}`) ? wanted : other;
    setFocus(agent);
    const el = document.getElementById(`agent-${agent}`);
    el?.scrollIntoView({ block: "nearest" });
    el?.focus({ preventScroll: true });
  }, []);

  const toggleAgent = useCallback((agentId: string) => {
    setBlown((cur) => {
      const next = new Set(cur);
      if (next.has(agentId)) next.delete(agentId);
      else next.add(agentId);
      return next;
    });
  }, []);

  const inspectAgent = useCallback(
    (agentId: string) => {
      const other = agentId.startsWith("page:") ? `unit:${agentId.slice(5)}` : agentId;
      const resolved = document.getElementById(`agent-${agentId}`) || !document.getElementById(`agent-${other}`) ? agentId : other;
      setBlown((cur) => (cur.has(resolved) ? cur : new Set(cur).add(resolved)));
      focusAgent(resolved);
    },
    [focusAgent],
  );

  const [jump, setJump] = useState<string | null>(null);
  const showActivity = (agent: string) => {
    setStreamFilter("all");
    setFollow(false);
    setLens("stream");
    setJump(agent);
  };
  useEffect(() => {
    if (lens !== "stream" || !jump) return;
    inspectAgent(jump);
    setJump(null);
  }, [jump, lens, inspectAgent]);

  // A7: opened from a search hit (`?entry=…&agent=…&turn=…&q=…`). Load back to the entry,
  // open its turn and its agent, then mark the words and scroll to them.
  const [hit, setHit] = useState<{ entry: number; agent: string; turn: number; q: string } | null>(null);
  const [revealTurn, setRevealTurn] = useState<{ n: number; agent: string } | null>(null);
  useEffect(() => {
    const params = new URLSearchParams(window.location.search);
    const entry = Number(params.get("entry"));
    setRevealTurn(null);
    if (!params.has("entry") || !Number.isFinite(entry)) {
      setHit(null);
      return;
    }
    setHit({ entry, agent: params.get("agent") ?? "", turn: Number(params.get("turn")) || 1, q: params.get("q") ?? "" });
    setLens("stream");
    window.history.replaceState(null, "", window.location.pathname);
  }, [id]);
  // Each mounted PastTurn reconstructs its agents. Limit that work to explicit batches,
  // independent of transcript length and the number of streamed pushes per second.
  const [historyLimit, setHistoryLimit] = useState(HISTORY_BATCH);
  const hiddenTurns = Math.max(0, turns.length - 1 - historyLimit);
  const searchIndex = useMemo(() => revealTurn ? turns.findIndex(t => t.n === revealTurn.n) : -1, [turns, revealTurn]);
  const hitLoaded = !!hit && !!detail && data.historyReady && (hit.entry >= data.windowStart || !data.hasOlder);
  useEffect(() => {
    if (hit && detail && data.historyReady && !hitLoaded && !data.loadingOlder && !data.olderError) void data.loadOlder();
  }, [hit, detail, data.historyReady, hitLoaded, data.loadingOlder, data.olderError, data.loadOlder, data.windowStart]);
  useEffect(() => {
    if (!hit || !hitLoaded) return;
    const past = hit.turn < current.n && turns.some((t) => t.n === hit.turn);
    if (past) setRevealTurn({ n: hit.turn, agent: hit.agent });
    else if (hit.agent) inspectAgent(hit.agent);
    const timers: number[] = [];
    timers.push(
      window.setTimeout(() => {
        const agentEl = document.getElementById(`agent-${past ? `t${hit.turn}-` : ""}${hit.agent}`);
        // Clearing the hit ends this effect's timers, so it is cleared last.
        if (markWords(agentEl ?? runRef.current, hit.q)) return setHit(null);
        // The words may be in the agent's raw output, which renders only once opened.
        const raw = agentEl?.querySelector<HTMLDetailsElement>("details.agent-raw");
        if (raw && !raw.open) {
          raw.open = true;
          timers.push(
            window.setTimeout(() => {
              if (!markWords(agentEl, hit.q)) agentEl?.scrollIntoView({ block: "center" });
              setHit(null);
            }, 120),
          );
        } else {
          agentEl?.scrollIntoView({ block: "center" });
          setHit(null);
        }
      }, 150),
    );
    return () => timers.forEach((t) => window.clearTimeout(t));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hitLoaded]);
  useEffect(() => () => clearMarks(), [id]);

  const runHeadline = useMemo(() => {
    if (!detail) return "";
    if (detail.phase === "awaiting_approval") return "Plan ready — awaiting your approval";
    if (detail.phase === "planning") {
      const master = list.find((s) => s.id === "master");
      return master?.summary.headline || "Planning";
    }
    if (detail.active) {
      const working = list.filter((s) => s.state === "working");
      const workingWorkers = working.filter((s) => s.role === "worker");
      const active = workingWorkers.length ? workingWorkers : working;
      if (active.length === 1) {
        const only = active[0]!;
        const who = only.id === "master" ? "Master" : only.title.replace(/^Worker · /, "");
        return `${who}: ${only.summary.headline}`;
      }
      if (active.length > 1) {
        return `${active.length} workers active · ${active[0]!.summary.headline}`;
      }
      return phaseLabel(detail);
    }
    if (detail.cancelled) return "Cancelled";
    if (detail.phase === "done") {
      if (detail.merged && detail.merge_commit) return `Merged into ${detail.base || "the project"}`;
      const passed = detail.pages.filter((p) => p.state === "passed").length;
      return detail.pages.length > 0 ? `Completed · ${passed}/${detail.pages.length} passed` : "Completed";
    }
    if (detail.phase === "failed") return "Run failed";
    return phaseLabel(detail);
  }, [detail, list]);

  const openTab = useCallback(
    (t: string) => {
      setTab(t);
      if (narrow) {
        sheetReturnToComposerRef.current = isDirectAgent || t === "subagent";
        setSheet(true);
      } else {
        setPanelOpen(true);
      }
    },
    [narrow, setTab, isDirectAgent, setPanelOpen],
  );
  const [previewLaunch, setPreviewLaunch] = useState(0);
  const [previewRoute, setPreviewRoute] = useState("/");
  const [previewView, setPreviewView] = useState<PreviewView | null>(null);
  useEffect(() => {
    setPreviewLaunch(0);
    setPreviewRoute("/");
    setPreviewView(null);
  }, [id]);
  const openLivePreview = useCallback(
    (route?: string) => {
      if (route) setPreviewRoute(route);
      setPreviewLaunch((n) => n + 1);
      openTab("preview");
    },
    [openTab],
  );

  const approveNow = useCallback(async () => {
    await api.approve(id).catch((err) => toast(err.message));
    await data.reload();
    data.refollow();
  }, [id, data]);

  useEffect(() => {
    setRunContext({
      id,
      pages,
      focusAgent,
      openTab,
      approve: phase === "awaiting_approval" ? () => void approveNow() : undefined,
      reject: phase === "awaiting_approval" ? () => void api.reject(id).then(() => data.reload()) : undefined,
    });
    return () => setRunContext(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id, pages.join(","), phase, focusAgent, openTab, approveNow]);

  useEffect(() => {
    const waiting = takeAttachments(id);
    if (waiting.length) window.setTimeout(() => composer.current?.attach(waiting), 50);
  }, [id]);

  useOn<{ path: string; line?: number }>("preview", ({ path, line }) => {
    setFileOpen({ path, line, n: Date.now() });
    openTab("files");
  });
  useOn("files-toggle", () => {
    if (tab === "files" && panelOpen && !narrow) setPanelOpen(false);
    else openTab("files");
  });
  useOn<Chip>("chip-jump", (chip) => {
    if (chip.kind === "file") {
      const full = resolvedPath(chip.value) ?? chip.value;
      emit("preview", { path: full, line: chip.line });
    } else if (chip.kind === "page") focusAgent(`page:${chip.value}`);
    else if (chip.kind === "agent") focusAgent(chip.value.startsWith("worker:") ? `page:${chip.value.slice(7)}` : chip.value);
    else if (chip.kind === "key") navigate(`/dictionary?q=${encodeURIComponent(chip.value)}`);
  });

  const hasDetail = Boolean(detail);
  useEffect(() => {
    const panel = splitPanel.current;
    if (narrow || !panel) return;
    if (panelOpen) {
      panel.expand();
      if (panel.getSize().asPercentage < 15) {
        panel.resize("44%");
      }
    } else {
      panel.collapse();
    }
  }, [panelOpen, narrow, splitPanel, hasDetail]);

  const keyStateRef = useRef({
    cite,
    focus,
    focusAgent,
    list,
    narrow,
    openTab,
    panelOpen,
    setPanelOpen,
    sheet,
    toggleAgent,
  });
  keyStateRef.current = {
    cite,
    focus,
    focusAgent,
    list,
    narrow,
    openTab,
    panelOpen,
    setPanelOpen,
    sheet,
    toggleAgent,
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const s = keyStateRef.current;
      const mod = e.metaKey || e.ctrlKey;
      if (mod && e.key === "\\") {
        e.preventDefault();
        if (s.narrow) setSheet((v) => !v);
        else s.setPanelOpen(!s.panelOpen);
        return;
      }
      if (e.defaultPrevented || (s.narrow && s.sheet) || typingTarget(e.target)) return;
      if (e.key === "Escape") {
        if (s.cite) {
          setCite(null);
          return;
        }
        if (s.panelOpen) {
          e.preventDefault();
          s.setPanelOpen(false);
        }
        return;
      }
      if (mod || e.altKey) return;
      const view = views[Number(e.key) - 1];
      if (view) {
        e.preventDefault();
        setLens(view[0]);
        return;
      }
      const nodes = [...(runRef.current?.querySelectorAll<HTMLElement>("[data-agent]") ?? [])];
      const ids = nodes.map((n) => n.dataset.agent!).filter(Boolean);
      if (!ids.length) return;
      const at = Math.max(0, ids.indexOf(s.focus ?? ""));
      if (e.key === "j" || e.key === "k") {
        e.preventDefault();
        const next = e.key === "j" ? Math.min(ids.length - 1, (s.focus ? at : -1) + 1) : Math.max(0, (s.focus ? at : 0) - 1);
        const idNext = ids[next];
        if (idNext) s.focusAgent(idNext);
      } else if (e.key === "Enter" && s.focus && s.focus !== "you") {
        e.preventDefault();
        s.toggleAgent(s.focus);
      } else if (e.key === "e" && s.focus) {
        e.preventDefault();
        const surface = s.list.find((item) => item.id === s.focus);
        const path = surface ? fileTarget(surface) : null;
        if (path && looksLikePath(path)) emit("preview", { path });
        else s.openTab("files");
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  useEffect(() => {
    const onUp = () => {
      const sel = window.getSelection();
      const text = sel?.toString().trim();
      if (!sel || !text || !sel.rangeCount) return;
      const node = sel.anchorNode instanceof Element ? sel.anchorNode : sel.anchorNode?.parentElement;
      const box = node?.closest("[data-agent-text]") as HTMLElement | null;
      if (!box) return;
      const to = box.dataset.agentText || "master";
      const rect = sel.getRangeAt(0).getBoundingClientRect();
      const boxRect = box.getBoundingClientRect();
      const anchorX = Math.max(8, Math.min(boxRect.left, window.innerWidth - 320));
      setCite({ x: anchorX, y: rect.top, text, to: to === "you" ? "master" : to });
      setCiteNote("");
    };
    document.addEventListener("mouseup", onUp);
    return () => document.removeEventListener("mouseup", onUp);
  }, []);

  const handleEditFromHere = useCallback(
    (turnNum: number, revertFiles: boolean) => {
      void api
        .rewind(id, turnNum, revertFiles)
        .then((res) => {
          if (res.message) composer.current?.setText(res.message);
          composer.current?.focus();
          data.reloadNotes();
          void data.reload();
          toast(revertFiles ? `Rewound to turn ${turnNum} and reverted files` : `Rewound to turn ${turnNum} (kept changes)`);
        })
        .catch((err) => toast("Could not rewind", err instanceof Error ? err.message : String(err)));
    },
    [id, data],
  );

  const handleForkFromHere = useCallback(
    (turnNum: number) => {
      void api
        .forkRun(id, { from_turn: turnNum, yes: detail?.mode === "agent" })
        .then((res) => {
          toast("Branched run forked", `Opening ${res.id} from turn ${turnNum}`, 2500);
          navigate(`/runs/${encodeURIComponent(res.id)}`);
        })
        .catch((err) => toast("Could not fork turn", err instanceof Error ? err.message : String(err)));
    },
    [id, detail?.mode],
  );

  const stashDraft = () => {
    const raw = composer.current ? messageText(composer.current.read()) : "";
    if (!raw.trim()) return;
    try {
      localStorage.setItem(`taskmaster.stash.${id}`, raw);
      setStashText(raw);
      composer.current?.clear();
      toast("Draft stashed", "Click Restore draft whenever you want it back.", 2200);
    } catch {
      toast("Could not stash draft");
    }
  };

  const restoreStash = () => {
    if (!stashText) return;
    composer.current?.setText(stashText);
    composer.current?.focus();
    try {
      localStorage.removeItem(`taskmaster.stash.${id}`);
    } catch {
      /* ignore */
    }
    setStashText(null);
  };

  const send = async (message: { text: string; chips: Chip[]; attachments: Chip[] }, opts?: { alt?: boolean }) => {
    if (sendingNote) return;
    const text = messageText(message);
    if (!text && feedbackItems.length === 0 && stagedFiles.length === 0) return;

    // Never guess when ownership of an attached feedback item is ambiguous.
    const hasAmbiguous = feedbackItems.some((item, idx) => {
      const chk = feedbackChecks[idx];
      const explicit = item.kind === "diff" || item.kind === "preview" ? item.owner : undefined;
      return Boolean(chk?.ambiguous && !explicit);
    });
    if (hasAmbiguous) {
      toast("Choose an owner", "Pick which worker should receive each ambiguous item before sending.");
      return;
    }

    const explicitChipTarget = message.chips.some((c) => c.kind === "agent" || c.kind === "page");
    const explicitTo = noteTarget(message.chips);
    // A note on a finished run starts a new turn below; on an active run Enter uses the
    // person's Queue/Steer default and Ctrl/Cmd+Enter does the other (A1).
    const finished = !!detail && !detail.active && (detail.phase === "done" || detail.phase === "failed");
    if (reviewPicked && finished && detail.branch) {
      try {
        await api.reviewRun(id, text);
        composer.current?.clear();
        cancelDraftPersist();
        draftTextRef.current = "";
        writeRunDraft(id, { text: "", feedback: feedbackItemsRef.current, clientId: draftClientIdRef.current });
        composerChipsRef.current = [];
        composerAttachmentsRef.current = [];
        setReviewStarted((n) => n + 1);
      } catch (err) {
        toast("The review did not start", err instanceof Error ? err.message : String(err));
      }
      return;
    }
    const active = !!detail?.active;
    const defaultQueue = p.chatSendMode !== "steer";
    const queued = active ? (opts?.alt ? !defaultQueue : defaultQueue) : false;
    const mode = finished || queued ? runMode : undefined;
    setSendingNote(true);
    try {
      const uploadedNames: string[] = [];
      for (const att of stagedFiles) {
        try {
          const saved = await api.addAttachment(id, { name: att.name, mime: att.mime, data_base64: att.data_base64 });
          uploadedNames.push(saved.name);
        } catch {
          toast("Attachment failed", att.name);
        }
      }
      const noteText =
        uploadedNames.length > 0
          ? `${text}${text ? "\n\n" : ""}Attached files: ${uploadedNames.join(", ")}`
          : text;

      if (feedbackItems.length > 0) {
        const byOwner = new Map<string, FeedbackContextItem[]>();
        feedbackItems.forEach((item, idx) => {
          const target = explicitChipTarget
            ? explicitTo
            : isDirectAgent
              ? "master"
              : resolvedOwnerForItem(item, feedbackChecks[idx], explicitTo) ?? "master";
          const bucket = byOwner.get(target) ?? [];
          bucket.push(item);
          byOwner.set(target, bucket);
        });
        const entriesByOwner = [...byOwner.entries()];
        if (entriesByOwner.length === 1) {
          const [owner, ctx] = entriesByOwner[0]!;
          await api.addNote(id, owner, noteText, mode, queued, {
            context: ctx,
            client_id: draftClientId,
          });
        } else {
          await api.addNotesBatch(id, {
            notes: entriesByOwner.map(([owner, ctx], idx) => ({
              to: owner,
              text: noteText,
              context: ctx,
              client_id: `${draftClientId}:${idx}:${owner}`,
            })),
            mode,
            queued,
            client_id: draftClientId,
          });
        }
      } else if (noteText.trim()) {
        await api.addNote(id, explicitTo, noteText, mode, queued, { client_id: draftClientId });
      }
      setFeedbackItems([]);
      setFeedbackChecks([]);
      setStagedFiles([]);
      cancelDraftPersist();
      draftTextRef.current = "";
      composerChipsRef.current = [];
      composerAttachmentsRef.current = [];
      setDraftClientId(newFeedbackClientId());
      clearRunDraft(id);
      composer.current?.clear();
      data.reloadNotes();
      if (finished) {
        setFollow(true);
        await data.reload();
        data.refollow();
      }
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err));
    } finally {
      setSendingNote(false);
    }
  };

  const terminalWorkers = useMemo(() => {
    const out: { id: string; label: string }[] = [];
    for (const pg of detail?.pages ?? []) {
      out.push({ id: `page:${pg.id}`, label: `Worker · ${pg.id}` });
    }
    for (const s of allSurfaces) {
      if (s.role === "subagent" && s.isolation === "worktree") {
        out.push({ id: s.id, label: `Subagent · ${s.title}` });
      }
    }
    return out;
  }, [detail?.pages, allSurfaces]);

  const opened = useMemo(() => new Set(turns.flatMap(t => t.notes)), [turns]);
  const selectedRepo = useMemo(
    () => detail?.multi_repo_task?.repos.find((r) => r.id === selectedRepoId) ?? null,
    [detail?.multi_repo_task, selectedRepoId],
  );
  const openActionPreviewUrl = useCallback(
    (url: string) => {
      if (url.startsWith("http://") || url.startsWith("https://")) {
        // Open the exact verified ready URL (including port and path) without starting an unrelated daemon preview server.
        setExternalPreviewUrl(url);
        setTab("preview");
        if (narrow) {
          sheetReturnToComposerRef.current = isDirectAgent;
          setSheet(true);
        } else {
          setPanelOpen(true);
        }
        return;
      }
      setExternalPreviewUrl(null);
      if (url.startsWith("/")) openLivePreview(url);
      else openLivePreview();
    },
    [narrow, isDirectAgent, setTab, setPanelOpen, openLivePreview],
  );
  const panelBodyRef = useRef<HTMLDivElement>(null);
  const panelScrollRef = useRef<Map<string, number>>(new Map());
  const prevTabRef = useRef<PanelTab>(tab);

  useEffect(() => {
    const body = panelBodyRef.current;
    if (body && prevTabRef.current !== tab) {
      panelScrollRef.current.set(prevTabRef.current, body.scrollTop);
      prevTabRef.current = tab;
      const saved = panelScrollRef.current.get(tab) ?? 0;
      requestAnimationFrame(() => {
        if (panelBodyRef.current) panelBodyRef.current.scrollTop = saved;
      });
    } else {
      prevTabRef.current = tab;
    }
  }, [tab]);

  useLayoutEffect(() => {
    const scroller = scrollRef.current;
    if (scroller && prevLensRef.current !== lens) {
      lensScrollRef.current.set(prevLensRef.current, scroller.scrollTop);
      prevLensRef.current = lens;
      const saved = lensScrollRef.current.get(lens) ?? 0;
      restoringLensRef.current = true;
      scroller.scrollTop = saved;
      lastScrollTopRef.current = scroller.scrollTop;
      window.setTimeout(() => {
        restoringLensRef.current = false;
      }, 0);
    } else {
      prevLensRef.current = lens;
    }
  }, [lens]);

  if (data.error && (!detail || !data.historyReady)) {
    return <div className="page"><Problem error="Couldn’t open the run activity." onRetry={data.retryHistory} /></div>;
  }

  if (!detail) return <FlowSkeleton />;

  const pending = notes.filter((n) => !n.delivered && !removed.has(n.id));
  // A note that opened a turn is shown as that turn's message, not again down here.
  const delivered = notes.filter((n) => n.delivered && !opened.has(n.id));
  const settled = !detail.active && (detail.phase === "done" || detail.phase === "failed");
  const sideVisible = narrow ? sheet : panelOpen;
  const totalDiff = diffStats?.total;
  const hasTotalDiff = !!totalDiff && (totalDiff.added > 0 || totalDiff.removed > 0 || totalDiff.files > 0);

  const pastTurn = (index: number) => {
    const turn = turns[index]!;
    return <PastTurn key={turn.n} turn={turn} next={turns[index + 1]}
      reveal={revealTurn?.n === turn.n ? revealTurn.agent : null}
      entries={shown} detail={detail} ledger={ledgerEntries}
      onEditFromHere={handleEditFromHere} onForkFromHere={handleForkFromHere}
      onOpenTurnDiff={openTurnDiff} />;
  };

  const terminalStack = (
    <div className="run-term-stack">
      <RunActionsPanel
        runId={id}
        workerId={terminalWorker}
        repoId={selectedRepoId}
        repoName={selectedRepo?.name ?? null}
        onOpenPreviewUrl={openActionPreviewUrl}
        onAttachFeedback={(item) => attachFeedback(item, false)}
      />
      <RunTerminalPane
        runId={id}
        workerId={terminalWorker}
        repoId={selectedRepoId}
        repoName={selectedRepo?.name ?? null}
        availableWorkers={terminalWorkers}
        onSelectWorker={setTerminalWorker}
        onAttachFeedback={(item) => attachFeedback(item, false)}
      />
      <details className="run-term-log-fold">
        <summary className="small muted">Agent command log</summary>
        <TerminalTab run={id} entries={entries} project={settings.data?.project ?? ""} onRan={() => void data.catchUp()} />
      </details>
    </div>
  );

  const panel = (
    <div className="panel" data-testid="right-panel">
      <div className="panel-tabs" role="tablist" aria-label="Run tools">
        {visiblePanels.map((t) => (
          <div key={t} className={`panel-tab ${t === tab ? "on" : ""}`} role="tab" aria-selected={t === tab}>
            <button
              type="button"
              className="panel-tab-name"
              data-testid={`panel-tab-${t}`}
              onClick={() => setTab(t)}
            >
              {t === "subagent" && inspectedSurface ? inspectedSurface.title : TAB_LABEL[t]}
            </button>
          </div>
        ))}
      </div>
      <div className="panel-body" ref={panelBodyRef}>
        {panelReady && tab === "changes" && (
          <ReviewLens
            id={id}
            scope={reviewUnit}
            setScope={setReviewUnit}
            detail={detail}
            diffStats={diffStats}
            ghReady={!!gh}
            defaultDiffMode={reviewDiffMode}
            selectedTurn={reviewTurn}
            previewRoute={previewRoute}
            onPreviewRouteChange={setPreviewRoute}
            onPreviewStatusChange={setPreviewView}
            onCapture={handleDesignCapture}
            onAttachFeedback={(item) => attachFeedback(item, false)}
            onReload={() => {
              void data.reload();
              data.reloadNotes();
            }}
          />
        )}
        {panelReady && tab === "files" && <FilesPanel run={id} open={fileOpen} layout="vertical" visible={sideVisible} />}
        {panelReady && tab === "attempts" && <AttemptsTab run={id} detail={detail} visible={sideVisible} />}
        {panelReady && tab === "preview" && (
          <div className="preview-stack">
            <LivePreview
              id={id}
              detail={detail}
              onCapture={handleDesignCapture}
              autoStartNonce={previewLaunch}
              route={previewRoute}
              externalUrl={externalPreviewUrl}
              onClearExternalUrl={() => setExternalPreviewUrl(null)}
              onRouteChange={setPreviewRoute}
              onStatusChange={setPreviewView}
            />
            <BrowserTab
              run={id}
              detail={detail}
              entries={entries}
              liveRunning={previewView?.state === "running"}
              activeRoute={previewRoute}
              onSelectRoute={(route) => {
                setExternalPreviewUrl(null);
                openLivePreview(route);
              }}
            />
          </div>
        )}
        {panelReady && tab === "computer" && <RunComputerPanel active={detail.active} surfaces={list} />}
        {panelReady && tab === "terminal" && (
          !narrow && bottomTerminalOpen ? (
            <div className="pad stack muted small" data-testid="terminal-in-bottom-drawer-notice">
              <span>Terminal is open in the bottom drawer so you can keep Changes or Files open here.</span>
              <div className="row gap">
                <button type="button" className="ghost small" onClick={() => setTab("changes")}>
                  Open Changes
                </button>
                <button type="button" className="ghost small" onClick={() => setTab("files")}>
                  Open Files
                </button>
              </div>
            </div>
          ) : (
            terminalStack
          )
        )}
        {panelReady && tab === "subagent" && (
          inspectedSurface ? (
            <SubagentInspector
              runId={id}
              detail={detail}
              surface={inspectedSurface}
              allSurfaces={allSurfaces}
              onSelectAgent={(aid) => inspectSubagent(aid)}
              onClose={closeSubagentInspector}
              onUseResultInParent={(item, focusParent) => {
                attachFeedback(item, focusParent);
                if (focusParent && narrow) closeNarrowSheet();
              }}
              onSteered={() => {
                data.reloadNotes();
                void data.reload();
              }}
            />
          ) : (
            <div className="pad muted small" data-testid="subagent-inspector-empty">
              {data.historyReady
                ? "Select an agent link in the chat to inspect its activity here."
                : "Loading subagent activity…"}
            </div>
          )
        )}
      </div>
    </div>
  );

  const main = (
    <div className="run-main">
      <header className="flow-top" style={{ viewTransitionName: morphName(id) } as React.CSSProperties}>
        <div className="flow-top-status">
          {detail.active ? (
            <Loader2 size={14} strokeWidth={1.8} className="spin-ico agent-ico working" aria-hidden />
          ) : detail.phase === "done" ? (
            <Check size={14} strokeWidth={2} className="agent-ico done" aria-hidden />
          ) : detail.phase === "failed" ? (
            <AlertCircle size={14} strokeWidth={1.8} className="agent-ico failed" aria-hidden />
          ) : null}
          <span className="flow-top-headline clip" data-testid="run-headline" title={runHeadline}>
            {runHeadline}
          </span>
          {!detail.merged && <span className="flow-top-phase">{phaseLabel(detail)}</span>}
          {hasTotalDiff && (
            <button
              type="button"
              className="agent-diff-btn mono"
              data-testid="run-diff-stat"
              title={`View full run diff (${totalDiff.files} file${totalDiff.files === 1 ? "" : "s"})`}
              onClick={() => { setReviewUnit(null); setLens("review"); }}
            >
              <span className="diff-add">+{totalDiff.added}</span>
              {totalDiff.removed > 0 && <span className="diff-del">-{totalDiff.removed}</span>}
            </button>
          )}
          {detail.merged && detail.merge_commit ? (
            <span className="merged-into" data-testid="merged-into">
              <GitMerge size={12} aria-hidden /> {detail.base || "the project"}{" "}
              <button
                type="button"
                className="mono merge-hash"
                onClick={() => {
                  void navigator.clipboard?.writeText(detail.merge_commit ?? "");
                  toast("Copied", detail.merge_commit ?? "", 2500);
                }}
              >
                {detail.merge_commit}
              </button>
              {!detail.active && <UndoMerge id={id} undone={detail.undone} onDone={() => void data.reload()} />}
            </span>
          ) : (
            detail.branch ? (
              <span className="flow-top-branch mono clip" title={detail.branch}>
                <GitBranch size={12} aria-hidden /> {detail.branch}{detail.hold ? " · PR" : ""}
              </span>
            ) : detail.workspace_mode === "local" ? (
              <span className="flow-top-perm" title="Direct local checkout mode" data-testid="run-workspace-local">
                <FolderGit2 size={12} aria-hidden /> Local
              </span>
            ) : null
          )}
          {detail.budget_usd && detail.budget_usd > 0 && (
            <span
              className="flow-top-budget mono"
              title={`Spend cap: ${usd(detail.spent.cost_usd)} of ${usd(detail.budget_usd)}`}
            >
              {usd(detail.spent.cost_usd)} / {usd(detail.budget_usd)}
            </span>
          )}
          {detail.race && (
            <Link to={`/races/${encodeURIComponent(detail.race)}`} className="flow-top-perm" data-testid="run-race">
              Race · compare
            </Link>
          )}
          {detail.goal && <GoalStatus goal={detail.goal} />}
          {detail.permission_mode && (
            <span className={`flow-top-perm ${detail.permission_mode}`} data-testid="run-permission" title="This run's permission mode">
              <ShieldCheck size={12} strokeWidth={1.9} aria-hidden /> {permissionLabel(detail.permission_mode)}
            </span>
          )}
          {detail.computer_use && (
            <button
              type="button"
              className="flow-top-perm"
              data-testid="run-computer"
              title="Open Computer & Virtual Browser view for this run"
              onClick={() => openTab("computer")}
            >
              <Monitor size={12} strokeWidth={1.8} aria-hidden /> Computer
            </button>
          )}
        </div>
        <div className="flow-top-actions">
          {!detail.active && (detail.cancelled || !["done", "failed", "awaiting_approval"].includes(detail.phase)) && (
            <button
              type="button"
              className="ghost small"
              data-testid="run-resume"
              title={detail.cancelled ? "Resume this cancelled run, keeping any passed pages" : "Resume run"}
              onClick={() =>
                void api
                  .resume(id)
                  .then(() => {
                    data.refollow();
                    void data.reload();
                  })
                  .catch((err) => toast("Could not resume run", err instanceof Error ? err.message : String(err)))
              }
            >
              Resume
            </button>
          )}
          {(detail.active || detail.phase === "awaiting_approval") && (
            <CancelControl
              id={id}
              detail={detail}
              activeWorkers={activeWorkers}
              onCancelled={(mode) => {
                data.patch({ cancelling: mode });
                void data.reload();
              }}
              onRestartWorker={(page) => void restartWorker(page)}
            />
          )}
          <button
            type="button"
            className="small"
            data-testid="open-vscode"
            title="Open this run in VS Code"
            onClick={() => void openRunInEditor(id, "vscode")}
          >
            <Code2 size={13} strokeWidth={1.8} aria-hidden />
            <span>VS Code</span>
          </button>
          <button
            type="button"
            className={`small preview-open-btn ${previewView?.state === "running" ? "is-live" : ""}`}
            data-testid="open-preview"
            title="Start and open live app preview"
            onClick={() => {
              setExternalPreviewUrl(null);
              openLivePreview();
            }}
          >
            {previewView?.state === "running" && <span className="preview-live-dot" aria-hidden />}
            <MonitorPlay size={13} strokeWidth={1.8} aria-hidden />
            <span>Preview</span>
          </button>
          <button
            type="button"
            className={`small ghost ${narrow ? (sheet && tab === "terminal" ? "on" : "") : bottomTerminalOpen ? "on" : ""}`}
            data-testid="toggle-bottom-terminal"
            aria-pressed={narrow ? sheet && tab === "terminal" : bottomTerminalOpen}
            title={narrow ? "Open terminal drawer" : "Toggle bottom terminal drawer while keeping Changes/Files open on the right"}
            onClick={() => {
              if (narrow) {
                setTab("terminal");
                sheetReturnToComposerRef.current = true;
                setSheet((v) => !(v && tab === "terminal"));
              } else {
                setBottomTerminalOpen((v) => !v);
              }
            }}
          >
            <SquareTerminal size={13} strokeWidth={1.8} aria-hidden />
            <span>Terminal</span>
          </button>
          <button
            type="button"
            className="ghost small icon-btn"
            aria-label="Copy a link to this run"
            title="Copy a link to this run (works on any device paired with this daemon)"
            data-testid="copy-run-link"
            onClick={() => void navigator.clipboard?.writeText(`${window.location.origin}/runs/${encodeURIComponent(id)}`).then(() => toast("Run link copied", undefined, 2000))}
          >
            <Link2 size={14} strokeWidth={1.7} aria-hidden />
          </button>
          <button
            type="button"
            className={`ghost small icon-btn ${sideVisible ? "on" : ""}`}
            aria-label={sideVisible ? "Hide side panel" : "Show side panel"}
            aria-pressed={sideVisible}
            title="Toggle side panel (⌘\)"
            onClick={() => {
              if (narrow) {
                sheetReturnToComposerRef.current = isDirectAgent || Boolean(inspectedSubagentId);
                setSheet((v) => !v);
              } else {
                setPanelOpen(!panelOpen);
              }
            }}
          >
            <PanelRight size={14} strokeWidth={1.7} aria-hidden />
          </button>
        </div>
      </header>

      {detail.multi_repo_task && detail.multi_repo_task.repos.length > 0 && (
        <div className="run-multi-repo-bar row gap wrap" data-testid="multi-repo-switcher" role="region" aria-label="Multi-repo task repositories">
          <span className="small muted">Repos:</span>
          {detail.multi_repo_task.repos.map((r) => (
            <button
              key={r.id}
              type="button"
              className={`ghost small mono ${selectedRepoId === r.id ? "on" : ""}`}
              data-testid={`multi-repo-btn-${r.id}`}
              aria-pressed={selectedRepoId === r.id}
              onClick={() => setSelectedRepoId(r.id)}
              title={`${r.repo_path} (base ${r.base_branch}${r.base_sha ? ` @ ${r.base_sha.slice(0, 7)}` : ""})`}
            >
              <GitBranch size={12} aria-hidden /> {r.name} · {r.base_branch}
            </button>
          ))}
        </div>
      )}

      <div className={`run-navigation ${isDirectAgent ? "is-direct-agent" : ""}`}>
        <nav aria-label="Run views" data-testid="lens-bar">
          {views.map(([key, label], index) => {
            const displayLabel = isDirectAgent && key === "stream" ? "Chat" : label;
            const showAgentBadge = key === "swarm" && newAgentCount > 0;
            return (
              <button
                key={key}
                type="button"
                className={isDirectAgent && key !== "stream" ? "run-nav-secondary" : undefined}
                aria-current={lens === key ? "page" : undefined}
                aria-keyshortcuts={String(index + 1)}
                title={`${displayLabel} (${index + 1})`}
                onClick={() => {
                  if (key === "swarm") setNewAgentCount(0);
                  setLens(key);
                }}
                data-testid={`lens-${key}`}
              >
                {displayLabel}
                {showAgentBadge && (
                  <span className="run-nav-count mono" data-testid="agents-new-count" aria-label={`${newAgentCount} new agents`}>
                    ({newAgentCount})
                  </span>
                )}
              </button>
            );
          })}
        </nav>
        {lens === "stream" && list.length > 1 && (
          <div className="stream-filters" role="group" aria-label="Filter stream">
            {(
              [
                ["all", "All"],
                ["active", "Active"],
                ["edits", "Edits"],
                ["issues", "Issues"],
              ] as const
            ).map(([key, label]) => (
              <button
                key={key}
                type="button"
                aria-pressed={streamFilter === key}
                onClick={() => setStreamFilter(key)}
              >
                {label}
              </button>
            ))}
          </div>
        )}
      </div>

      <div
        ref={scrollRef}
        className={`run-scroll ${lens !== "stream" ? "run-scroll-wide" : ""}`}
        onWheel={(e) => {
          if (lens === "stream" && e.deltaY < 0) leaveFollow();
        }}
        onTouchStart={(e) => {
          scrollTouchYRef.current = e.touches[0]?.clientY ?? null;
        }}
        onTouchMove={(e) => {
          const y = e.touches[0]?.clientY;
          if (lens === "stream" && scrollTouchYRef.current !== null && y !== undefined && y > scrollTouchYRef.current) leaveFollow();
        }}
        onTouchEnd={() => {
          scrollTouchYRef.current = null;
        }}
        onScroll={(e) => {
          const el = e.currentTarget;
          const top = el.scrollTop;
          const delta = top - lastScrollTopRef.current;
          lastScrollTopRef.current = top;
          lensScrollRef.current.set(lens, top);
          if (lens !== "stream") return;
          const nearBottom = el.scrollHeight - top - el.clientHeight <= 64;
          if (restoringLensRef.current) {
            if (nearBottom) setFollow(true);
            return;
          }
          if (!nearBottom) {
            cancelFollowFrame();
            setFollow(false);
          } else if (delta >= -1) {
            setFollow(true);
          } else {
            cancelFollowFrame();
            setFollow(false);
          }
        }}
      >
        {lens === "stream" && <RunMilestones id={id} detail={detail} onReload={() => void data.reload()} />}
        {lens === "mission" && (
          <MissionLens
            id={id}
            detail={detail}
            surfaces={list}
            diffStats={diffStats}
            onReload={() => void data.reload()}
            onRestartWorker={(page) => void restartWorker(page)}
            onOpenDiff={(page) => {
              openPageDiff(page);
            }}
            onJumpToStream={showActivity}
            onApproved={() => {
              void data.reload();
              data.refollow();
            }}
          />
        )}

        {lens === "swarm" && (
          <SwarmLens
            id={id}
            detail={detail}
            surfaces={list}
            later={current.n > 1}
            workersState={workerBoard}
            onInspect={showActivity}
            onReload={() => void data.reload()}
          />
        )}

        {lens === "review" && (
          <ReviewLens
            id={id}
            scope={reviewUnit}
            setScope={setReviewUnit}
            detail={detail}
            diffStats={diffStats}
            ghReady={!!gh}
            defaultDiffMode={reviewDiffMode}
            selectedTurn={reviewTurn}
            previewRoute={previewRoute}
            onPreviewRouteChange={setPreviewRoute}
            onPreviewStatusChange={setPreviewView}
            onCapture={handleDesignCapture}
            onAttachFeedback={(item) => attachFeedback(item, false)}
            onReload={() => {
              void data.reload();
              data.reloadNotes();
            }}
          />
        )}

        {lens === "telemetry" && <TelemetryLens id={id} detail={detail} ledger={ledger} />}

        {lens === "stream" && (
          <div className="run-thread">
            {searchIndex >= 0 && searchIndex < hiddenTurns && (
              <section aria-label="Search result">
                <div className="flow-earlier-bar">
                  Search result
                  <button className="ghost small" onClick={() => setRevealTurn(null)}>Dismiss result</button>
                </div>
                {pastTurn(searchIndex)}
              </section>
            )}
            {(hiddenTurns > 0 || data.hasOlder) && (
              <div className="flow-earlier-bar" data-testid="load-older-bar">
                {data.olderError && <span role="alert">{data.olderError}</span>}
                <button type="button" className="ghost small" data-testid="load-older" disabled={data.loadingOlder}
                  onClick={() => {
                    setFollow(false);
                    if (hiddenTurns && !data.olderError) setHistoryLimit(n => n + HISTORY_BATCH);
                    else {
                      if (!hit) setHistoryLimit(n => n + HISTORY_BATCH);
                      void data.loadOlder();
                    }
                  }}>
                  {data.loadingOlder ? "Loading earlier activity…" : data.olderError ? "Try again" :
                    hiddenTurns ? `Show ${Math.min(HISTORY_BATCH, hiddenTurns)} earlier turn${hiddenTurns === 1 ? "" : "s"}` :
                    "Load earlier activity"}
                </button>
              </div>
            )}
            {turns.length > 1 && <div className="past-turn-list">
              {turns.slice(hiddenTurns, -1).map((_, i) => pastTurn(hiddenTurns + i))}
            </div>}
            <Flow
              turn={current.n > 1 ? { n: current.n, text: current.text, mode: current.mode, past: false } : undefined}
              detail={detail}
              list={filteredList}
              focus={focus}
              blown={blown}
              onToggleAgent={toggleAgent}
              onFocusAgent={inspectAgent}
              diffStats={diffStats}
              onOpenDiff={openPageDiff}
              onRestartWorker={(page) => void restartWorker(page)}
              approvals={toolApprovals.list}
              onTool={toolApprovals.answer}
              interactions={interactions.list}
              onAnswerInteraction={interactions.answer}
              onEditFromHere={detail.active ? undefined : handleEditFromHere}
              onForkFromHere={detail.active ? undefined : handleForkFromHere}
              ask={
                phase === "awaiting_approval" ? (
                  <ApprovalAsk
                    id={id}
                    detail={detail}
                    composer={composer}
                    onOptimistic={data.patch}
                    onDone={() => {
                      void data.reload();
                      data.refollow();
                    }}
                  />
                ) : null
              }
            />

            <WebSources runId={id} entries={entries} research={detail.plan?.research} />
            <ElicitationPanel elicitations={elicitations} onResolved={loadElicitations} />

            {detail.budget_guard?.active ? (
              <BudgetGuardNotice id={id} guard={detail.budget_guard} onDone={() => { setFollow(true); void data.reload(); data.refollow(); }} />
            ) : detail.limit && detail.error && phase !== "done" && phase !== "failed" ? (
              <LimitNotice id={id} limit={detail.limit} message={detail.error} onDone={() => { setFollow(true); void data.reload(); data.refollow(); }} />
            ) : (
              detail.error && phase !== "done" && phase !== "failed" && (
                <p className="flow-fail">
                  <Rich text={detail.error} />
                </p>
              )
            )}
            {settled && (
              <EndLine
                detail={detail}
                diffStats={diffStats}
                onDiff={() => openTurnDiff(current.n)}
                onPreview={() => openLivePreview()}
                onRetry={() => {
                  setFollow(true);
                  void data.reload();
                  data.refollow();
                }}
                onLens={setLens}
                onFocusComposer={() => composer.current?.focus()}
              />
            )}
            {settled && detail.branch && <ReviewAsk id={id} started={reviewStarted} />}

            {(pending.length > 0 || delivered.length > 0) && (
              <section className="flow-notes">
                {pending.map((n) => (
                  <div
                    key={n.id}
                    className={`flow-note ${settled ? "is-next-turn" : ""} ${n.queued ? "is-queued" : ""}`}
                    data-testid={n.queued ? "queued-note" : "draft"}
                  >
                    <header className="flow-role">
                      <h2>You</h2>
                      <span className="flow-state">
                        {settled
                          ? "starting a new turn…"
                          : n.queued
                            ? `queued for next turn${n.mode ? ` · ${n.mode}` : ""}`
                            : `steering ${noteTargetLabel(n.to)}`}
                      </span>
                      {n.queued && !settled && (
                        <button
                          type="button"
                          className="link small"
                          onClick={() => {
                            void api.promoteNote(id, n.id).then(() => {
                              data.reloadNotes();
                              toast("Promoted to steer now");
                            });
                          }}
                        >
                          Send now
                        </button>
                      )}
                      <button
                        type="button"
                        className="link small"
                        onClick={() => setEditingNote({ id: n.id, text: n.text })}
                      >
                        Edit
                      </button>
                      <button
                        type="button"
                        className="link small"
                        onClick={() => {
                          setRemoved((r) => new Set(r).add(n.id));
                          void api.editNote(id, n.id).then(data.reloadNotes, () => {
                            setRemoved((r) => {
                              const next = new Set(r);
                              next.delete(n.id);
                              return next;
                            });
                            toast("The note was not removed");
                          });
                          undoable("Removed the note", () => void api.addNote(id, n.to, n.text, n.mode, n.queued).then(data.reloadNotes));
                        }}
                      >
                        Remove
                      </button>
                    </header>
                    <div className="flow-said">
                      {editingNote?.id === n.id ? (
                        <form
                          className="inline-note-edit"
                          onSubmit={(e) => {
                            e.preventDefault();
                            void api.editNote(id, n.id, editingNote.text.trim() || undefined).then(() => {
                              setEditingNote(null);
                              data.reloadNotes();
                            });
                          }}
                        >
                          <input
                            type="text"
                            autoFocus
                            value={editingNote.text}
                            onChange={(e) => setEditingNote({ id: n.id, text: e.target.value })}
                            onKeyDown={(e) => {
                              if (e.key === "Escape") setEditingNote(null);
                            }}
                          />
                          <button type="submit" className="small primary">
                            Save
                          </button>
                          <button type="button" className="small ghost" onClick={() => setEditingNote(null)}>
                            Cancel
                          </button>
                        </form>
                      ) : (
                        <Rich text={n.text} />
                      )}
                      {n.context && n.context.length > 0 && (
                        <div className="note-context-strip" data-testid="note-context-chips">
                          {n.context.map((ctx, cIdx) => {
                            const info = feedbackChipSummary(ctx);
                            return (
                              <SemanticLink
                                key={cIdx}
                                kind={info.semKind}
                                variant={info.variant}
                                label={info.label}
                                meta={info.meta}
                                testId={`note-context-chip-${ctx.kind}`}
                                onClick={() => {
                                  if (ctx.kind === "diff") openTurnDiff();
                                  else if (ctx.kind === "terminal") openTab("terminal");
                                  else if (ctx.kind === "preview") openLivePreview(ctx.route);
                                  else if (ctx.kind === "subagent") inspectSubagent(ctx.agent_id);
                                }}
                              />
                            );
                          })}
                        </div>
                      )}
                    </div>
                  </div>
                ))}
                {delivered.map((n) => {
                  const outcome = detail.active
                    ? "in progress"
                    : detail.phase === "done"
                      ? "accepted"
                      : detail.phase === "failed" || detail.cancelled
                        ? "declined"
                        : "delivered";
                  return (
                    <div key={n.id} className="flow-note is-delivered" data-testid="delivered-note">
                      <header className="flow-role">
                        <h2>You</h2>
                        <span className="flow-state" data-testid="delivered-note-status">
                          received by {noteTargetLabel(n.to)} · turn {current.n} · {outcome}
                        </span>
                      </header>
                      <div className="flow-said">
                        <Rich text={n.text} />
                        {n.context && n.context.length > 0 && (
                          <div className="note-context-strip" data-testid="delivered-note-context-chips">
                            {n.context.map((ctx, cIdx) => {
                              const info = feedbackChipSummary(ctx);
                              return (
                                <SemanticLink
                                  key={cIdx}
                                  kind={info.semKind}
                                  variant={info.variant}
                                  label={info.label}
                                  meta={info.meta}
                                  testId={`delivered-context-chip-${ctx.kind}`}
                                  onClick={() => {
                                    if (ctx.kind === "diff") openTurnDiff();
                                    else if (ctx.kind === "terminal") openTab("terminal");
                                    else if (ctx.kind === "preview") openLivePreview(ctx.route);
                                    else if (ctx.kind === "subagent") inspectSubagent(ctx.agent_id);
                                  }}
                                />
                              );
                            })}
                          </div>
                        )}
                      </div>
                    </div>
                  );
                })}
              </section>
            )}
          </div>
        )}
      </div>

      {/* Ambient Floating Approval & Interaction Dock across non-stream lenses */}
      {lens !== "stream" && (
        <ApprovalDock
          list={toolApprovals.list}
          onAnswer={toolApprovals.answer}
          interactions={interactions.list}
          onAnswerInteraction={interactions.answer}
        />
      )}

      {lens === "stream" && !pinned && (
        <button
          type="button"
          className="jump-live"
          data-testid="jump-live"
          onClick={() => {
            setFollow(true);
            scrollToLatest();
          }}
        >
          <ChevronDown size={13} aria-hidden />
          Scroll to end
        </button>
      )}
      <div className="composer-bar">
        {(activeWorkers.length > 0 || activeSwarmCount > 0) && (
          <div className="subagent-live-bar" data-testid="subagent-live-bar">
            {activeWorkers.map((w) => (
              <button
                key={w.id}
                type="button"
                className="subagent-live-chip"
                title={w.headline ?? w.label}
                onClick={() => {
                  if (w.id.startsWith("delegate/") || w.id.startsWith("delegate:")) {
                    inspectSubagent(w.id);
                  } else {
                    showActivity(w.id);
                  }
                }}
              >
                <span className="subagent-live-dot" aria-hidden />
                <span className="mono">{w.page}</span>
                {w.headline && <span className="muted clip">{w.headline}</span>}
              </button>
            ))}
            {activeSwarmCount > 0 && (
              <button
                type="button"
                className="subagent-live-chip"
                onClick={() => setLens("swarm")}
                title="Open Agents"
              >
                <span className="subagent-live-dot" aria-hidden />
                <span className="mono">{activeSwarmCount} active</span>
              </button>
            )}
          </div>
        )}
        <AttachmentStrip
          files={stagedFiles}
          onRemove={(idx) => setStagedFiles((prev) => prev.filter((_, i) => i !== idx))}
          testId="run-staged-attachments"
        />
        <input
          ref={followUpFileInput}
          type="file"
          multiple
          accept="image/*,.txt,.md,.json,.log,.csv"
          style={{ display: "none" }}
          onChange={async (e) => {
            const next = await readStagedAttachments(e.target.files, (title, msg) => toast(title, msg));
            if (next.length > 0) setStagedFiles((prev) => [...prev, ...next]);
            e.target.value = "";
          }}
        />
        {feedbackItems.length > 0 && (
          <div className="feedback-chips-tray" data-testid="feedback-chips-tray" aria-label="Attached feedback context">
            {feedbackItems.map((item, idx) => {
              const info = feedbackChipSummary(item);
              const chk = feedbackChecks[idx];
              const resolvedOwner = resolvedOwnerForItem(item, chk, "master");
              const isAmbiguous = Boolean(chk?.ambiguous && !resolvedOwner);
              return (
                <div
                  key={`${item.kind}:${idx}`}
                  className={`feedback-chip ${chk?.stale ? "is-stale" : ""} ${isAmbiguous ? "is-ambiguous" : ""}`}
                  data-testid={`feedback-chip-${item.kind}`}
                  data-owner={resolvedOwner ?? ""}
                >
                  <div className="feedback-chip-main">
                    <SemanticLink
                      kind={info.semKind}
                      variant={info.variant}
                      label={info.label}
                      meta={info.meta}
                      onClick={() => {
                        if (item.kind === "diff") openTurnDiff();
                        else if (item.kind === "terminal") openTab("terminal");
                        else if (item.kind === "preview") openLivePreview(item.route);
                        else if (item.kind === "subagent") inspectSubagent(item.agent_id);
                      }}
                    />
                    {isAmbiguous && chk?.owners ? (
                      <label className="feedback-owner-pick small">
                        <span className="muted">Owner:</span>
                        <select
                          aria-label={`Choose worker for ${info.label}`}
                          data-testid="feedback-owner-select"
                          value=""
                          onChange={(e) => {
                            const picked = e.target.value;
                            if (!picked) return;
                            setFeedbackItems((prev) =>
                              prev.map((it, i) =>
                                i === idx && (it.kind === "diff" || it.kind === "preview")
                                  ? { ...it, owner: picked }
                                  : it,
                              ),
                            );
                          }}
                        >
                          <option value="">Choose worker…</option>
                          {chk.owners.map((o) => (
                            <option key={o} value={o}>
                              {o}
                            </option>
                          ))}
                          {availableFeedbackWorkers
                            .filter((w) => !chk.owners.includes(w))
                            .map((w) => (
                              <option key={w} value={w}>
                                {w}
                              </option>
                            ))}
                        </select>
                      </label>
                    ) : (
                      <span className="feedback-chip-owner mono small muted" data-testid="feedback-chip-owner">
                        → {resolvedOwner ?? "master"}
                      </span>
                    )}
                    <button
                      type="button"
                      className="ghost icon-btn"
                      aria-label={`Remove ${info.label}`}
                      data-testid={`feedback-chip-remove-${item.kind}`}
                      onClick={() => setFeedbackItems((prev) => prev.filter((_, i) => i !== idx))}
                    >
                      <X size={11} aria-hidden />
                    </button>
                  </div>
                  {chk?.stale && chk.stale_reason && (
                    <div className="feedback-chip-warn small" role="status" data-testid="feedback-stale-warning">
                      <AlertTriangle size={11} aria-hidden />
                      <span>{chk.stale_reason}</span>
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
        <Composer
          ref={composer}
          bus
          pages={pages}
          agents={["master", "workers", "reviewer", "verifier", ...pages.map((p) => `worker:${p}`)]}
          suggestion={settled ? detail.suggestion?.text : undefined}
          onChange={(m) => {
            const prev = draftTextRef.current;
            draftTextRef.current = m.text;
            composerChipsRef.current = m.chips;
            composerAttachmentsRef.current = m.attachments;
            if (m.text !== prev) {
              scheduleDraftPersist(id);
            }
          }}
          placeholder={
            settled
              ? reviewPicked && detail.branch
                ? "What should the reviewer look at? It reads this run's changes."
                : runMode === "code"
                ? "Ask the master for a change. It starts a new turn below."
                : "Ask for a fix or a change. It starts a new turn below."
              : p.chatSendMode === "steer"
                ? "Steer now (Enter) or queue for next turn (⌘↵). @ files, # PRs, $ skills"
                : "Queue for next turn (Enter) or steer now (⌘↵). @ files, # PRs, $ skills"
          }
          onSend={(m, opts) => void send(m, opts)}
          onAltUp={() => {
            const lastQueued = [...pending].reverse().find((n) => n.queued) ?? pending[pending.length - 1];
            if (!lastQueued) return;
            setEditingNote({ id: lastQueued.id, text: lastQueued.text });
          }}
          footer={
            <div className="composer-foot-unified run-composer-foot">
              <div className="composer-group">
                <ModePicker<PickMode>
                  value={reviewPicked && settled && detail.branch ? "review" : runMode}
                  onChange={(m) => {
                    setReviewPicked(m === "review");
                    if (m !== "review") setRunMode(m);
                  }}
                  review={settled && !!detail.branch}
                  label="Who takes the next turn"
                  side="top"
                />
                {!detail.active && <SwitchProviders id={id} detail={detail} onSwitched={() => void data.reload()} />}
              </div>
              <div className="composer-group composer-end-actions">
                <span className="muted small run-composer-hint">
                  {settled ? (
                    "Enter to send"
                  ) : p.chatSendMode === "steer" ? (
                    <>
                      <kbd>Enter</kbd> Steer · <kbd>⌘↵</kbd> Queue
                    </>
                  ) : (
                    <>
                      <kbd>Enter</kbd> Queue · <kbd>⌘↵</kbd> Steer
                    </>
                  )}
                </span>
                {stashText ? (
                  <button
                    type="button"
                    className="ghost small"
                    onClick={restoreStash}
                    title="Restore stashed prompt draft"
                    data-testid="restore-stash-btn"
                  >
                    <Bookmark size={12} aria-hidden /> Restore draft
                  </button>
                ) : (
                  <button
                    type="button"
                    className="comp-icon-btn"
                    onClick={stashDraft}
                    title="Stash current composer text for later"
                    aria-label="Stash draft"
                    data-testid="stash-draft-btn"
                  >
                    <Bookmark size={13} aria-hidden />
                  </button>
                )}
                <DictateButton composer={composer} testId="run-dictate-btn" />
                <button
                  type="button"
                  className="comp-icon-btn"
                  aria-label="Attach files"
                  title="Attach screenshots or reference files"
                  onClick={() => followUpFileInput.current?.click()}
                  data-testid="run-attach-btn"
                >
                  <Paperclip size={13} aria-hidden />
                </button>
                <button
                  type="button"
                  className="send-btn"
                  aria-label="Send message"
                  disabled={sendingNote}
                  onClick={() => {
                    const msg = composer.current?.read();
                    if (msg && (messageText(msg) || stagedFiles.length > 0 || feedbackItems.length > 0)) void send(msg);
                  }}
                >
                  <ArrowUp size={15} />
                </button>
              </div>
            </div>
          }
        />
      </div>
    </div>
  );

  return (
    <SubagentInspectContext.Provider value={inspectSubagent}>
      <div
        ref={runRef}
        className={`run ${isDirectAgent ? "is-direct-agent" : ""} ${narrow ? "narrow" : ""} ${!narrow && !panelOpen ? "panel-shut" : ""}`}
      >
        {narrow ? (
          <>
            {main}
            <Sheet
              open={sheet}
              onClose={closeNarrowSheet}
              onReturnFocus={
                sheetReturnToComposerRef.current
                  ? () => composer.current?.focus()
                  : undefined
              }
            >
              {sheet ? panel : null}
            </Sheet>
          </>
        ) : (
          <div className="run-desktop-stack">
            <Group orientation="horizontal" id="taskmaster-run" className="run-split" defaultLayout={split.defaultLayout} onLayoutChanged={split.onLayoutChanged}>
              <Panel id="run-main" minSize="40%" className="run-split-main">
                {main}
              </Panel>
              <Separator className={`split-handle ${panelOpen ? "" : "gone"}`} disabled={!panelOpen} />
              <Panel id="run-panel" panelRef={splitPanel} defaultSize={0} minSize="24%" maxSize="60%" collapsible collapsedSize={0} className="run-split-panel">
                <aside className="run-panel" hidden={!panelOpen}>
                  {panelReady && panel}
                </aside>
              </Panel>
            </Group>
            {bottomTerminalOpen && (
              <section
                className="run-bottom-terminal"
                data-testid="bottom-terminal-drawer"
                aria-label="Bottom terminal drawer"
              >
                <div className="run-bottom-terminal-head row between gap">
                  <div className="row gap small">
                    <SquareTerminal size={13} aria-hidden />
                    <strong>Terminal &amp; Actions</strong>
                    {selectedRepo && <span className="mono muted">repo: {selectedRepo.name}</span>}
                  </div>
                  <button
                    type="button"
                    className="ghost icon-btn"
                    data-testid="close-bottom-terminal"
                    aria-label="Close bottom terminal drawer"
                    onClick={() => setBottomTerminalOpen(false)}
                  >
                    <X size={14} aria-hidden />
                  </button>
                </div>
                <div className="run-bottom-terminal-body">
                  {terminalStack}
                </div>
              </section>
            )}
          </div>
        )}
        {cite && (
          <div className="cite-pop" style={{ left: cite.x, top: Math.max(8, cite.y - 76) }} onMouseUp={(e) => e.stopPropagation()} data-testid="cite-pop">
            <input placeholder="Optional comment" value={citeNote} onChange={(e) => setCiteNote(e.target.value)} />
            <div className="row gap">
              <button
                type="button"
                className="primary small"
                onClick={() => {
                  composer.current?.insert({
                    kind: "cite",
                    label: `“${cite.text.slice(0, 28)}${cite.text.length > 28 ? "…" : ""}”`,
                    value: citeNote ? `${cite.text}\n${citeNote}` : cite.text,
                    to: cite.to || "master",
                    comment: citeNote || undefined,
                  });
                  setCite(null);
                  window.getSelection()?.removeAllRanges();
                }}
              >
                Cite
              </button>
              <button
                type="button"
                className="small"
                title="Open a separate run with this passage quoted (keeps your current draft intact)"
                onClick={() => {
                  const quote = `> ${cite.text.split("\n").join("\n> ")}\n${citeNote ? `\n${citeNote}\n` : ""}`;
                  setCite(null);
                  window.getSelection()?.removeAllRanges();
                  navigate(`/runs/new?prompt=${encodeURIComponent(quote)}&mode=agent`);
                }}
              >
                Ask in new run
              </button>
              <button type="button" className="ghost small" aria-label="Dismiss cite" onClick={() => setCite(null)}>
                ×
              </button>
            </div>
          </div>
        )}
      </div>
    </SubagentInspectContext.Provider>
  );
}

function useLoadGh(): boolean {
  const [ok, setOk] = useState(false);
  useEffect(() => {
    api.gh().then((g) => setOk(!!g.account)).catch(() => setOk(false));
  }, []);
  return ok;
}

/** Take a merged run back out of the project, after asking once. The daemon refuses, with
 * the reason, when the run's files were edited since. */
function UndoMerge({ id, undone, onDone }: { id: string; undone?: RunDetail["undone"]; onDone: () => void }) {
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  if (undone) {
    return (
      <span className="undo-merge-done" data-testid="run-undone">
        undone in <span className="mono">{undone.commit}</span>
      </span>
    );
  }
  if (!asking) {
    return (
      <button type="button" className="undo-merge-btn" data-testid="undo-merge" title="Put back every file this run changed" onClick={() => setAsking(true)}>
        Undo
      </button>
    );
  }
  const confirm = async () => {
    setBusy(true);
    try {
      const done = await api.undo(id);
      toast("Run undone", `Commit ${done.commit} put ${done.files} file${done.files === 1 ? "" : "s"} back.`);
      onDone();
    } catch (err) {
      toast("Not undone", err instanceof Error ? err.message : String(err), 10000);
    } finally {
      setBusy(false);
      setAsking(false);
    }
  };
  return (
    <span className="undo-merge-ask" role="group" aria-label="Undo this run">
      <span>Put back every file it changed, in a new commit?</span>
      <button type="button" className="undo-merge-btn" data-testid="undo-merge-confirm" disabled={busy} onClick={() => void confirm()}>
        {busy ? "Undoing…" : "Undo run"}
      </button>
      <button type="button" className="undo-merge-btn quiet" disabled={busy} onClick={() => setAsking(false)}>
        Keep
      </button>
    </span>
  );
}

/** Mark each word of `q` (three letters or more) inside `root` with the `run-hit`
 * highlight, scroll to the first, and say whether any was found. The CSS Highlight API
 * leaves React's DOM alone; without it, the first match is only scrolled to. */
function markWords(root: HTMLElement | null, q: string): boolean {
  if (!root) return false;
  const terms = q.toLowerCase().split(/[^\p{L}\p{N}]+/u).filter((w) => w.length >= 3);
  if (!terms.length) return false;
  const ranges: Range[] = [];
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode() as Text | null; node && ranges.length < 50; node = walker.nextNode() as Text | null) {
    const lower = node.data.toLowerCase();
    for (const term of terms) {
      for (let at = lower.indexOf(term); at >= 0 && ranges.length < 50; at = lower.indexOf(term, at + term.length)) {
        const range = document.createRange();
        range.setStart(node, at);
        range.setEnd(node, at + term.length);
        ranges.push(range);
      }
    }
  }
  if (!ranges.length) return false;
  document.documentElement.setAttribute("data-run-find-highlights", "1");
  const registry = (CSS as unknown as { highlights?: Map<string, unknown> }).highlights;
  const HighlightCtor = (window as unknown as { Highlight?: new (...r: Range[]) => unknown }).Highlight;
  if (registry && HighlightCtor) registry.set("run-hit", new HighlightCtor(...ranges));
  ranges[0]!.startContainer.parentElement?.scrollIntoView({ block: "center" });
  return true;
}

function clearMarks() {
  document.documentElement.removeAttribute("data-run-find-highlights");
  (CSS as unknown as { highlights?: Map<string, unknown> }).highlights?.delete("run-hit");
}
