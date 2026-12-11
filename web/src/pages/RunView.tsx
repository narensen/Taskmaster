// A run is a clean T3 Code-style activity thread: live headline on top, your prompt,
// Master with its Overall Plan, and each parallel Worker with click-to-inspect activity
// and accessed files. A toggleable side panel holds files, diff, preview, and terminal.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Activity, AlertCircle, AlertTriangle, ArrowUp, Bookmark, Check, CheckCircle2, ChevronDown, Circle, Code2, Crosshair, FileCode2, FileDiff, FolderGit2, GitBranch, GitMerge, Link2, Loader2, MessageSquareText, Monitor, MonitorPlay, Network, PanelRight, Paperclip, ShieldCheck, X, XCircle } from "lucide-react";
import { Group, Panel, Separator, useDefaultLayout, usePanelRef } from "react-resizable-panels";
import { api, type DiffStats, type PendingElicitation, type PreviewCapture, type PreviewView, type ReviewJob, type RunDetail, type SwarmBoard } from "../api";
import { takeAttachments } from "../App";
import { setRunContext } from "../commands";
import { CancelControl, type ActiveWorkerItem } from "../components/CancelControl";
import { DictateButton } from "../components/DictateButton";
import { Composer, messageText, type ComposerHandle } from "../composer";
import { phaseLabel, usd } from "../format";
import { FilesPanel } from "../lazy";
import { emit, Sheet, toast, undoable, useOn, type Chip } from "../overlay";
import { ExternalLink, Rich, looksLikePath, openRunInEditor, resolvedPath } from "../paths";
import { markRunSeen, prefs, rememberRun, setPrefs, usePrefs } from "../prefs";
import { useSettings } from "../query";
import { Link, navigate } from "../router";
import { setRunChrome } from "../shell/runChrome";
import { Problem } from "../ui";
import { ApprovalDock } from "../run/ApprovalDock";
import { DiffTab, type Scope } from "../run/Diff";
import { Flow, FlowSkeleton, fileTarget, subagentRoute } from "../run/Flow";
import { useRunInteractions } from "../run/InteractionCard";
import { BudgetGuardNotice, LimitNotice } from "../run/LimitNotice";
import { LivePreview } from "../run/LivePreview";
import { ElicitationPanel } from "../run/McpAppFrame";
import { MissionLens } from "../run/MissionLens";
import { ReviewLens } from "../run/ReviewLens";
import { RunMilestones } from "../run/RunMilestones";
import { SwarmLens } from "../run/SwarmLens";
import { TelemetryLens } from "../run/TelemetryLens";
import { isAgentUnit, isComputerOrBrowserTool, useRun, useSurfaces, useTurns } from "../run/model";
import { PastTurn } from "../run/Turns";
import { SwitchProviders } from "../run/SwitchProviders";
import { ModePicker, useRunMode, type PickMode } from "../components/ModePicker";
import { AttachmentStrip, GoalStatus, permissionLabel, readStagedAttachments, type StagedAttachment } from "../components/RunOptions";
import { RsiPrompt } from "../components/RsiPrompt";
import { BrowserTab, TerminalTab } from "../run/Tabs";
import { useToolApprovals } from "../run/ToolApprovals";
import { WebSources } from "../run/WebSources";
import { RunComputerPanel } from "../run/RunComputerPanel";
import { morphName } from "./Gallery";

type Lens = "mission" | "stream" | "swarm" | "review" | "telemetry";
type StreamFilter = "all" | "active" | "edits" | "issues";

const PANELS = ["files", "diff", "preview", "computer", "terminal"] as const;
const TAB_LABEL: Record<(typeof PANELS)[number], string> = {
  files: "Files",
  diff: "Diff",
  preview: "Preview",
  computer: "Computer",
  terminal: "Terminal",
};

function panelTab(saved: string | undefined): (typeof PANELS)[number] {
  if (saved === "browser" || saved === "search") return "preview";
  if (saved && (PANELS as readonly string[]).includes(saved)) return saved as (typeof PANELS)[number];
  return "files";
}

function useNarrow(): boolean {
  const [narrow, setNarrow] = useState(() => window.matchMedia("(max-width: 900px)").matches);
  useEffect(() => {
    const q = window.matchMedia("(max-width: 900px)");
    const on = () => setNarrow(q.matches);
    q.addEventListener("change", on);
    return () => q.removeEventListener("change", on);
  }, []);
  return narrow;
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
    const t = setInterval(() => void load(job.id).catch(() => undefined), 1500);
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
  const skippedCount = checks.filter((c) => c.status === "skipped").length;
  const failedCount = checks.filter((c) => c.status === "failed").length;

  return (
    <section className="flow-end" data-testid="done-summary" aria-label="Run result">
      <header className="flow-role">
        <h2>{word}</h2>
        {!soloAgentRun && detail.pages.length > 0 && (
          <span className="flow-state">
            {passed} of {detail.pages.length} page{detail.pages.length === 1 ? "" : "s"} passed
          </span>
        )}
        {diffStats && diffStats.total.files > 0 && (
          <span className="flow-diff-badge mono">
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
          <div className="flow-tldr-label mono">TL;DR</div>
          <Rich text={takeaway} />
        </div>
      )}

      {files.length > 0 && (
        <div className="flow-files-strip">
          {visibleFiles.map((file) => (
            <button key={file} type="button" className="flow-file-chip mono" onClick={onDiff} title={`Inspect ${file}`}>
              <FileCode2 size={11} aria-hidden /> {file}
            </button>
          ))}
          {files.length > 8 && !showAllFiles && (
            <button type="button" className="link small" onClick={() => setShowAllFiles(true)}>
              +{files.length - 8} more
            </button>
          )}
        </div>
      )}

      {checks.length > 0 && (
        <div className="flow-checks-block">
          {(verifiedCount > 0 || failedCount > 0) && (
            <div className="flow-checks-meta muted small mono" data-testid="done-checks-meta">
              Proof: {verifiedCount} verified
              {skippedCount > 0 ? ` · ${skippedCount} skipped` : ""}
              {failedCount > 0 ? ` · ${failedCount} failed` : ""}
            </div>
          )}
          <div className="flow-checks-row" data-testid="done-checks" aria-label="Verification checks">
          {checks.map((chk) => {
            const st = chk.status;
            return (
              <span
                key={chk.name}
                className={`flow-check-pill st-${st}`}
                title={chk.detail || `${chk.name}: ${st}`}
              >
                {st === "passed" ? (
                  <CheckCircle2 size={12} aria-hidden />
                ) : st === "failed" ? (
                  <XCircle size={12} aria-hidden />
                ) : st === "waived" ? (
                  <AlertTriangle size={12} aria-hidden />
                ) : (
                  <Circle size={11} aria-hidden />
                )}
                <span className="mono">{chk.name}</span>
                {typeof chk.duration_ms === "number" && chk.duration_ms > 0 && (
                  <span className="flow-check-ms mono">{(chk.duration_ms / 1000).toFixed(1)}s</span>
                )}
                {st !== "passed" && <span className="flow-check-st">{st}</span>}
              </span>
            );
          })}
          </div>
        </div>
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
      ) : ok && detail.merged ? (
        <p className="flow-life" data-testid="done-pending">
          Nothing pending — all checks passed and changes merged cleanly.
        </p>
      ) : null}

      {detail.phase === "failed" && !detail.cancelled && !detail.limit && (
        <RsiPrompt kind="run" run={detail.id} error={detail.error ?? undefined} compact />
      )}

      <p className="flow-life">
        {detail.pages.map((p) => `${p.id} ${p.state}`).join("  ·  ")}
      </p>
      <div className="flow-actions">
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
  const settings = useSettings();
  const toolApprovals = useToolApprovals(id, detail?.pending_approvals, data.entries, () => void data.reload());
  const interactions = useRunInteractions(id, entries, !!detail?.active, () => void data.reload());
  const gh = useLoadGh();
  const [lens, setLens] = useState<Lens>(() => {
    const req = new URLSearchParams(window.location.search).get("lens");
    if (req === "mission" || req === "stream" || req === "swarm" || req === "review" || req === "telemetry") {
      return req;
    }
    return "stream";
  });
  const [streamFilter, setStreamFilter] = useState<StreamFilter>("all");
  const [focus, setFocus] = useState<string | null>(null);
  const [blown, setBlown] = useState<Set<string>>(() => new Set());
  const autoExpandedSoloRef = useRef<Set<string>>(new Set());
  const [sheet, setSheet] = useState(false);
  const [cite, setCite] = useState<{ x: number; y: number; text: string; to: string } | null>(null);
  const [citeNote, setCiteNote] = useState("");
  const [designCaptures, setDesignCaptures] = useState<PreviewCapture[]>([]);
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
  const [swarmBoard, setSwarmBoard] = useState<SwarmBoard | null>(null);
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
    const timer = window.setInterval(loadElicitations, 3000);
    return () => window.clearInterval(timer);
  }, [loadElicitations, detail?.phase, detail?.active, elicitations.length]);
  const [pr, setPr] = useState<string | null>(null);
  useEffect(() => {
    setDesignCaptures([]);
    setStagedFiles([]);
    setEditingNote(null);
    setPr(null);
    try {
      setStashText(localStorage.getItem(`taskmaster.stash.${id}`));
    } catch {
      setStashText(null);
    }
  }, [id]);
  useEffect(() => {
    const known = detail?.pr_url ?? detail?.flags?.pr_url;
    if (known) setPr(known);
  }, [detail?.pr_url, detail?.flags?.pr_url]);
  const handleDesignCapture = useCallback((capture: PreviewCapture) => {
    setDesignCaptures((prev) => {
      const exists = prev.some((c) => c.selector === capture.selector && c.path === capture.path);
      return exists ? prev : [...prev, capture];
    });
    composer.current?.focus();
  }, []);
  const [panelOpen, setPanelOpenState] = useState(() => prefs().runPanel);
  const setPanelOpen = useCallback((open: boolean) => {
    setPanelOpenState(open);
    setPrefs({ runPanel: open });
  }, []);
  const [removed, setRemoved] = useState<Set<string>>(() => new Set());
  const [tab, setTabState] = useState<(typeof PANELS)[number]>(() => panelTab(prefs().panelTab[id]));
  const [fileOpen, setFileOpen] = useState<{ path: string; line?: number; n: number } | null>(null);
  const splitPanel = usePanelRef();
  const split = useDefaultLayout({ id: "taskmaster-run", storage: localStorage });
  const [diffRequest, setDiffRequest] = useState<{ scope: Scope; page?: string; attempt?: number; n: number } | null>(null);
  const [diffStats, setDiffStats] = useState<DiffStats | null>(null);
  // Defer mounting the side panel body until the stream has painted (P6).
  const [panelReady, setPanelReady] = useState(false);
  const autoOpenedBuilderPreview = useRef<string | null>(null);
  useEffect(() => {
    setPanelReady(false);
    const go = () => setPanelReady(true);
    if ("requestIdleCallback" in window) {
      const h = window.requestIdleCallback(go, { timeout: 120 });
      return () => window.cancelIdleCallback(h);
    }
    const t = globalThis.setTimeout(go, 40);
    return () => globalThis.clearTimeout(t);
  }, [id]);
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
      const next = panelTab(t);
      setPanelReady(true);
      setTabState(next);
      setPrefs((p) => ({ panelTab: { ...p.panelTab, [id]: next } }));
    },
    [id],
  );

  const shown = entries;
  const ledgerEntries = useMemo(() => ledger?.entries ?? [], [ledger]);
  // Each note on a finished run is a turn of its own; only the latest one is live.
  const turns = useTurns(shown, data.entriesVersion, data.events, detail);
  const current = turns[turns.length - 1]!;
  const turnLedger = useMemo(() => (current.at ? ledgerEntries.filter((e) => e.at >= current.at!) : ledgerEntries), [ledgerEntries, current.at]);
  const list = useSurfaces(detail, shown, turnLedger, data.entriesVersion, current.start);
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
  const visiblePanels = useMemo(
    () => (Boolean(detail?.computer_use) || hasComputerTools ? PANELS : PANELS.filter((t) => t !== "computer")),
    [detail?.computer_use, hasComputerTools],
  );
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
  const swarmSignal = useMemo(
    () =>
      entries.reduce(
        (n, e) => n + (e.kind === "swarm_post" || e.kind === "swarm_worker_start" || e.kind === "swarm_worker_done" ? 1 : 0),
        0,
      ),
    [entries],
  );
  useEffect(() => {
    let alive = true;
    api
      .swarm(id)
      .then((b) => {
        if (alive) setSwarmBoard(b);
      })
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, [id, swarmSignal, detail?.phase]);
  const swarmWorkers = useMemo(() => Object.values(swarmBoard?.workers ?? {}), [swarmBoard]);
  const activeSwarmCount = useMemo(
    () => swarmWorkers.filter((w) => w.state === "working" || w.state === "waiting").length,
    [swarmWorkers],
  );
  const pages = detail?.plan?.pages.map((p) => p.id) ?? detail?.pages.map((p) => p.id) ?? [];
  const phase = detail?.phase;
  const pageStatesKey = detail?.pages.map((p) => `${p.id}:${p.state}:${p.repairs}`).join(",") ?? "";

  useEffect(() => {
    autoExpandedSoloRef.current.clear();
    setBlown(new Set());
  }, [id]);

  useEffect(() => {
    rememberRun(id);
    setPinned(true);
  }, [id]);

  // Smart auto-scroll: coalesce into one rAF and only touch scrollTop when scrollHeight grew (P7).
  const lastScrollHeightRef = useRef(0);
  const scrollRafRef = useRef(0);
  useEffect(() => {
    if (!detail?.active || !pinned) return;
    if (scrollRafRef.current) return;
    scrollRafRef.current = requestAnimationFrame(() => {
      scrollRafRef.current = 0;
      const el = scrollRef.current;
      if (!el) return;
      const h = el.scrollHeight;
      if (h !== lastScrollHeightRef.current) {
        lastScrollHeightRef.current = h;
        el.scrollTop = h;
      }
    });
  }, [detail?.active, pinned, data.entriesVersion, list.length]);
  useEffect(
    () => () => {
      if (scrollRafRef.current) cancelAnimationFrame(scrollRafRef.current);
      scrollRafRef.current = 0;
      lastScrollHeightRef.current = 0;
    },
    [id],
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

  const openPageDiff = useCallback((page: string) => {
    emit("diff", { scope: "page", page });
  }, []);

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
  const hitLoaded = !!hit && !!detail && (hit.entry >= data.windowStart || !data.hasOlder);
  useEffect(() => {
    if (hit && detail && !hitLoaded && !data.loadingOlder) void data.loadOlder();
  }, [hit, detail, hitLoaded, data.loadingOlder, data.loadOlder]);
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
      setPanelOpen(true);
      if (narrow) setSheet(true);
    },
    [narrow, setTab],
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
    setTab("files");
    setPanelOpen(true);
    if (narrow) setSheet(true);
  });
  useOn("files-toggle", () => {
    if (tab === "files" && panelOpen && !narrow) setPanelOpen(false);
    else openTab("files");
  });
  useOn<{ scope: Scope; page?: string; attempt?: number }>("diff", (req) => {
    setDiffRequest({ ...req, n: Date.now() });
    openTab("diff");
  });
  useOn<Chip>("chip-jump", (chip) => {
    if (chip.kind === "file") {
      const full = resolvedPath(chip.value) ?? chip.value;
      emit("preview", { path: full, line: chip.line });
    } else if (chip.kind === "page") focusAgent(`page:${chip.value}`);
    else if (chip.kind === "agent") focusAgent(chip.value.startsWith("worker:") ? `page:${chip.value.slice(7)}` : chip.value);
    else if (chip.kind === "key") navigate(`/dictionary?q=${encodeURIComponent(chip.value)}`);
  });

  useEffect(() => {
    const panel = splitPanel.current;
    if (narrow) return;
    if (panelOpen) panel?.expand();
    else panel?.collapse();
  }, [panelOpen, narrow, splitPanel]);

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
      if (typingTarget(e.target)) return;
      if (e.key === "Escape") {
        if (s.cite) {
          setCite(null);
          return;
        }
        if (s.narrow && s.sheet) {
          setSheet(false);
          return;
        }
        if (s.panelOpen) {
          e.preventDefault();
          s.setPanelOpen(false);
        }
        return;
      }
      if (mod || e.altKey) return;
      if (e.key === "1") {
        e.preventDefault();
        setLens("mission");
        return;
      }
      if (e.key === "2") {
        e.preventDefault();
        setLens("stream");
        return;
      }
      if (e.key === "3") {
        e.preventDefault();
        setLens("swarm");
        return;
      }
      if (e.key === "4") {
        e.preventDefault();
        setLens("review");
        return;
      }
      if (e.key === "5") {
        e.preventDefault();
        setLens("telemetry");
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
    const text = messageText(message);
    if (!text && designCaptures.length === 0 && stagedFiles.length === 0) return;
    const explicitChipTarget = message.chips.some((c) => c.kind === "agent" || c.kind === "page");
    const explicitTo = noteTarget(message.chips);
    // A note on a finished run starts a new turn below; on an active run Enter uses the
    // person's Queue/Steer default and Ctrl/Cmd+Enter does the other (A1).
    const finished = !!detail && !detail.active && (detail.phase === "done" || detail.phase === "failed");
    if (reviewPicked && finished && detail.branch) {
      try {
        await api.reviewRun(id, text);
        composer.current?.clear();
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
      if (designCaptures.length > 0) {
        const byOwner = new Map<string, PreviewCapture[]>();
        for (const cap of designCaptures) {
          const target = explicitChipTarget ? explicitTo : cap.owner || "master";
          const listForOwner = byOwner.get(target) ?? [];
          listForOwner.push(cap);
          byOwner.set(target, listForOwner);
        }
        const notesBatch = [...byOwner.entries()].map(([owner, caps]) => {
          const sections = caps.map((c) => {
            const stylePairs = Object.entries(c.styles)
              .slice(0, 8)
              .map(([k, v]) => `${k}: ${v}`)
              .join("; ");
            const lines = [
              `[Design capture] selector: \`${c.selector}\` (${c.path})`,
              c.note ? `instruction: ${c.note}` : null,
              c.region ? `region: x=${c.region.x}, y=${c.region.y}, ${c.region.width}x${c.region.height}` : null,
              c.source_file ? `source: ${c.source_file}` : null,
              stylePairs ? `styles: ${stylePairs}` : null,
              c.outer_html ? `html: ${c.outer_html.slice(0, 400)}` : null,
            ].filter(Boolean);
            return lines.join("\n");
          });
          const body = [noteText, ...sections].filter(Boolean).join("\n\n");
          return { to: owner, text: body };
        });
        if (notesBatch.length === 1) {
          await api.addNote(id, notesBatch[0]!.to, notesBatch[0]!.text, mode, queued);
        } else {
          await api.addNotesBatch(id, { notes: notesBatch, mode, queued });
        }
        setDesignCaptures([]);
      } else if (noteText.trim()) {
        await api.addNote(id, explicitTo, noteText, mode, queued);
      }
      setStagedFiles([]);
      composer.current?.clear();
      data.reloadNotes();
      if (finished) {
        setPinned(true);
        await data.reload();
        data.refollow();
      }
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err));
    }
  };

  if (data.error && !detail) return <Problem error={data.error} onRetry={() => void data.reload()} />;
  if (!detail) return <FlowSkeleton />;

  const pending = notes.filter((n) => !n.delivered && !removed.has(n.id));
  // A note that opened a turn is shown as that turn's message, not again down here.
  const opened = new Set(turns.flatMap((t) => t.notes));
  const delivered = notes.filter((n) => n.delivered && !opened.has(n.id));
  const settled = !detail.active && (detail.phase === "done" || detail.phase === "failed");
  const sideVisible = narrow ? sheet : panelOpen;
  const totalDiff = diffStats?.total;
  const hasTotalDiff = !!totalDiff && (totalDiff.added > 0 || totalDiff.removed > 0 || totalDiff.files > 0);

  const panel = (
    <div className="panel" data-testid="right-panel">
      <div className="panel-tabs" role="tablist">
        {visiblePanels.map((t) => (
          <div key={t} className={`panel-tab ${t === tab ? "on" : ""}`} role="tab" aria-selected={t === tab}>
            <button type="button" className="panel-tab-name" onClick={() => setTab(t)}>
              {TAB_LABEL[t]}
            </button>
          </div>
        ))}
      </div>
      <div className="panel-body">
        {panelReady && tab === "files" && <FilesPanel run={id} open={fileOpen} layout="vertical" visible={sideVisible} />}
        {panelReady && tab === "diff" && <DiffTab run={id} detail={detail} request={diffRequest} visible={sideVisible} />}
        {panelReady && tab === "preview" && (
          <div className="preview-stack">
            <LivePreview
              id={id}
              detail={detail}
              onCapture={handleDesignCapture}
              autoStartNonce={previewLaunch}
              route={previewRoute}
              onRouteChange={setPreviewRoute}
              onStatusChange={setPreviewView}
            />
            <BrowserTab
              run={id}
              detail={detail}
              entries={entries}
              liveRunning={previewView?.state === "running"}
              activeRoute={previewRoute}
              onSelectRoute={(route) => openLivePreview(route)}
            />
          </div>
        )}
        {panelReady && tab === "computer" && <RunComputerPanel active={detail.active} surfaces={list} />}
        {panelReady && tab === "terminal" && <TerminalTab run={id} entries={entries} project={settings.data?.project ?? ""} onRan={() => void data.catchUp()} />}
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
          <span className="flow-top-phase">{phaseLabel(detail)}</span>
          {hasTotalDiff && (
            <button
              type="button"
              className="agent-diff-btn mono"
              data-testid="run-diff-stat"
              title={`View full run diff (${totalDiff.files} file${totalDiff.files === 1 ? "" : "s"})`}
              onClick={() => emit("diff", { scope: "run" })}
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
          {detail.phase === "done" && gh && detail.branch && (
            <button
              type="button"
              className="small"
              onClick={() =>
                void api
                  .draftPr(id)
                  .then((r) => setPr(r.url))
                  .catch((err) => toast("The pull request was not drafted", err.message))
              }
            >
              Draft pull request
            </button>
          )}
          {pr && <ExternalLink href={pr}>pull request</ExternalLink>}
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
            onClick={() => openLivePreview()}
          >
            {previewView?.state === "running" && <span className="preview-live-dot" aria-hidden />}
            <MonitorPlay size={13} strokeWidth={1.8} aria-hidden />
            <span>Preview</span>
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
            onClick={() => (narrow ? setSheet((v) => !v) : setPanelOpen(!panelOpen))}
          >
            <PanelRight size={14} strokeWidth={1.7} aria-hidden />
          </button>
        </div>
      </header>

      {/* 4-Lens Run Studio Switcher */}
      <nav className="lens-bar" role="tablist" aria-label="Run studio lenses" data-testid="lens-bar">
        <div className="lens-tabs">
          <button
            type="button"
            role="tab"
            aria-selected={lens === "mission"}
            className={`lens-tab ${lens === "mission" ? "on" : ""}`}
            onClick={() => setLens("mission")}
            title="Mission graph (1)"
            data-testid="lens-mission"
          >
            <Network size={13} aria-hidden />
            <span>Mission</span>
            {detail.plan && <span className="lens-badge mono">{detail.plan.pages.length}</span>}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={lens === "stream"}
            className={`lens-tab ${lens === "stream" ? "on" : ""}`}
            onClick={() => setLens("stream")}
            title="Live activity stream (2)"
            data-testid="lens-stream"
          >
            <MessageSquareText size={13} aria-hidden />
            <span>Stream</span>
            {activeWorkers.length > 0 && <span className="lens-badge live mono">{activeWorkers.length}</span>}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={lens === "swarm"}
            className={`lens-tab ${lens === "swarm" ? "on" : ""}`}
            onClick={() => setLens("swarm")}
            title="Swarm roster & message board (3)"
            data-testid="lens-swarm"
          >
            <Network size={13} aria-hidden />
            <span>Swarm</span>
            {swarmWorkers.length > 0 && (
              <span className={`lens-badge mono ${activeSwarmCount > 0 ? "live" : ""}`}>
                {activeSwarmCount > 0 ? activeSwarmCount : swarmWorkers.length}
              </span>
            )}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={lens === "review"}
            className={`lens-tab ${lens === "review" ? "on" : ""}`}
            onClick={() => setLens("review")}
            title="Code diff & review (4)"
            data-testid="lens-review"
          >
            <FileDiff size={13} aria-hidden />
            <span>Review</span>
            {hasTotalDiff && <span className="lens-badge diff mono">+{totalDiff.added}</span>}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={lens === "telemetry"}
            className={`lens-tab ${lens === "telemetry" ? "on" : ""}`}
            onClick={() => setLens("telemetry")}
            title="Telemetry & checkpoints (5)"
            data-testid="lens-telemetry"
          >
            <Activity size={13} aria-hidden />
            <span>Telemetry</span>
            {detail.spent.cost_usd > 0 && <span className="lens-badge mono">{usd(detail.spent.cost_usd)}</span>}
          </button>
        </div>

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
                className={`filter-chip ${streamFilter === key ? "on" : ""}`}
                onClick={() => setStreamFilter(key)}
              >
                {label}
              </button>
            ))}
          </div>
        )}
      </nav>

      <div
        ref={scrollRef}
        className={`run-scroll ${lens !== "stream" ? "run-scroll-wide" : ""}`}
        onScroll={(e) => {
          const el = e.currentTarget;
          const nearBottom = el.scrollHeight - el.scrollTop - el.clientHeight <= 64;
          setPinned((prev) => (prev === nearBottom ? prev : nearBottom));
        }}
      >
        {(lens === "stream" || lens === "mission") && (
          <RunMilestones
            id={id}
            detail={detail}
            onApprove={() => void approveNow()}
            onOpenReview={() => setLens("review")}
            onReload={() => void data.reload()}
          />
        )}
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
            onJumpToStream={(agentId) => {
              setLens("stream");
              window.setTimeout(() => inspectAgent(agentId), 30);
            }}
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
            signal={swarmSignal}
            onReload={() => {
              void data.reload();
              api.swarm(id).then(setSwarmBoard).catch(() => undefined);
            }}
          />
        )}

        {lens === "review" && (
          <ReviewLens
            id={id}
            detail={detail}
            diffStats={diffStats}
            ghReady={!!gh}
            previewRoute={previewRoute}
            onPreviewRouteChange={setPreviewRoute}
            onPreviewStatusChange={setPreviewView}
            onCapture={handleDesignCapture}
            onReload={() => {
              void data.reload();
              data.reloadNotes();
            }}
          />
        )}

        {lens === "telemetry" && <TelemetryLens id={id} detail={detail} ledger={ledger} />}

        {lens === "stream" && (
          <div className="run-thread">
            {data.hasOlder && (
              <div className="flow-earlier-bar" data-testid="load-older-bar">
                <button
                  type="button"
                  className="ghost small"
                  data-testid="load-older"
                  disabled={data.loadingOlder}
                  onClick={() => void data.loadOlder()}
                >
                  {data.loadingOlder
                    ? "Loading earlier history…"
                    : `Load earlier history (${data.olderCalls.length} earlier call${data.olderCalls.length === 1 ? "" : "s"})`}
                </button>
              </div>
            )}
            {turns.slice(0, -1).map((t, i) => (
              <PastTurn
                key={t.n}
                turn={t}
                reveal={revealTurn?.n === t.n ? revealTurn.agent : null}
                next={turns[i + 1]}
                entries={shown}
                detail={detail}
                ledger={ledgerEntries}
                onEditFromHere={handleEditFromHere}
                onForkFromHere={handleForkFromHere}
              />
            ))}
            <Flow
              turn={turns.length > 1 ? { n: current.n, text: current.text, mode: current.mode, past: false } : undefined}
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
              <BudgetGuardNotice id={id} guard={detail.budget_guard} onDone={() => { void data.reload(); data.refollow(); }} />
            ) : detail.limit && detail.error && phase !== "done" && phase !== "failed" ? (
              <LimitNotice id={id} limit={detail.limit} message={detail.error} onDone={() => { void data.reload(); data.refollow(); }} />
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
                onDiff={() => setLens("review")}
                onPreview={() => openLivePreview()}
                onRetry={() => {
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
                    </div>
                  </div>
                ))}
                {delivered.map((n) => (
                  <p key={n.id} className="flow-life">
                    Note to {noteTargetLabel(n.to)}: <Rich text={n.text} />
                  </p>
                ))}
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
            setPinned(true);
            const el = scrollRef.current;
            if (el) el.scrollTop = el.scrollHeight;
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
                    navigate(subagentRoute(id, w.id));
                  } else {
                    setLens("stream");
                    inspectAgent(w.id);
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
                title="Open Swarm roster"
              >
                <span className="subagent-live-dot" aria-hidden />
                <span className="mono">swarm: {activeSwarmCount} active</span>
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
        {designCaptures.length > 0 && (
          <div className="design-capture-chips" data-testid="design-capture-chips">
            {designCaptures.map((cap, idx) => (
              <span
                key={`${cap.path}:${cap.selector}:${idx}`}
                className="design-capture-chip mono small"
                data-testid="design-capture-chip"
                data-owner={cap.owner}
                title={cap.source_file ? `${cap.selector} (${cap.source_file}) → ${cap.owner}` : `${cap.selector} → ${cap.owner}`}
              >
                <Crosshair size={11} aria-hidden />
                <span className="design-capture-selector">{cap.selector}</span>
                <span className="muted">→ {cap.owner}</span>
                <button
                  type="button"
                  className="ghost icon-btn"
                  aria-label={`Remove captured element ${cap.selector}`}
                  onClick={() => setDesignCaptures((prev) => prev.filter((_, i) => i !== idx))}
                >
                  <X size={11} aria-hidden />
                </button>
              </span>
            ))}
          </div>
        )}
        <Composer
          ref={composer}
          bus
          pages={pages}
          agents={["master", "workers", "reviewer", "verifier", ...pages.map((p) => `worker:${p}`)]}
          suggestion={settled ? detail.suggestion?.text : undefined}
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
                {(runMode === "code" || swarmWorkers.length > 0) && (
                  <button
                    type="button"
                    className="model-pill comp-ghost-btn"
                    onClick={() => setLens("swarm")}
                    title="Manage parallel swarm workers on this run"
                    data-testid="composer-swarm-btn"
                  >
                    <Network size={12} aria-hidden />
                    <span>Swarm{swarmWorkers.length > 0 ? ` (${swarmWorkers.length})` : ""}</span>
                  </button>
                )}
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
                  onClick={() => {
                    const msg = composer.current?.read();
                    if (msg && (messageText(msg) || stagedFiles.length > 0 || designCaptures.length > 0)) void send(msg);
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
    <div ref={runRef} className={`run ${narrow ? "narrow" : ""} ${!narrow && !panelOpen ? "panel-shut" : ""}`}>
      {narrow ? (
        <>
          {main}
          {sheet && (
            <Sheet open={sheet} onClose={() => setSheet(false)}>
              {panel}
            </Sheet>
          )}
        </>
      ) : (
        <Group orientation="horizontal" id="taskmaster-run" className="run-split" defaultLayout={split.defaultLayout} onLayoutChanged={split.onLayoutChanged}>
          <Panel id="run-main" minSize="40%" className="run-split-main">
            {main}
          </Panel>
          <Separator className={`split-handle ${panelOpen ? "" : "gone"}`} disabled={!panelOpen} />
          <Panel id="run-panel" panelRef={splitPanel} defaultSize="38%" minSize="24%" maxSize="60%" collapsible collapsedSize={0} className="run-split-panel">
            <aside className="run-panel" hidden={!panelOpen}>
              {panel}
            </aside>
          </Panel>
        </Group>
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
