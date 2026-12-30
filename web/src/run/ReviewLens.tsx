import { Fragment, useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  Check,
  Copy,
  Eye,
  GitPullRequest,
  Layers,
  MessageSquarePlus,
  Network,
  Paperclip,
  Pencil,
  RefreshCw,
  Rocket,
  RotateCcw,
  Save,
  Search,
  Send,
  ShieldCheck,
  X,
} from "lucide-react";
import {
  api,
  ApiError,
  type DiffStats,
  type FeedbackContextItem,
  type PreviewCapture,
  type PreviewView,
  type PrPreparePayload,
  type PrStatusReport,
  type PrSyncReport,
  type ReviewFileTour,
  type ReviewJob,
  type ReviewTour,
  type RunDetail,
  type RunLinksPayload,
  type StackLayerPlan,
  type TurnCheckpointInfo,
} from "../api";
import { SemanticLink } from "../components/SemanticLink";
import { confirmDialog, toast } from "../overlay";
import { useNarrow } from "../shell/useNarrow";
import { ExternalLink } from "../paths";
import { setPrefs, usePrefs } from "../prefs";
import { navigate } from "../router";
import { parseDiff } from "./Diff";
import { LivePreview } from "./LivePreview";
import { globMatch } from "./model";
import { useReviewComments, type ReviewComment } from "./reviewDrafts";
import {
  DiffCodeText,
  DiffStyleToggle,
  buildSplitRows,
  computeIntralineMap,
  useDiffTokens,
  type DiffLine,
  type DiffStyle,
} from "../components/CodeDiff";

export type ReviewDiffMode = "turn" | "worker" | "run";

const AUTO_COLLAPSE_FILE_LINES = 300;
const AUTO_COLLAPSE_TOTAL_LINES = 800;

export function ReviewLens({
  scope,
  setScope,
  id,
  detail,
  diffStats,
  ghReady,
  onReload,
  onCapture,
  previewRoute,
  onPreviewRouteChange,
  onPreviewStatusChange,
  defaultDiffMode,
  selectedTurn: controlledTurn,
  onAttachFeedback,
}: {
  id: string;
  scope: string | null;
  setScope: (unit: string | null) => void;
  detail: RunDetail;
  diffStats: DiffStats | null;
  ghReady: boolean;
  onReload: () => void;
  onCapture?: (capture: PreviewCapture) => void;
  previewRoute?: string;
  onPreviewRouteChange?: (route: string) => void;
  onPreviewStatusChange?: (view: PreviewView | null) => void;
  /** Default diff scope ("turn" when opened from a completed chat turn, otherwise "run" or "worker"). */
  defaultDiffMode?: ReviewDiffMode;
  /** Specific turn to inspect when `diffMode === "turn"`. */
  selectedTurn?: number | null;
  /** Attach a diff hunk or line selection directly into the unified composer. */
  onAttachFeedback?: (item: FeedbackContextItem) => void;
}) {
  const prefs = usePrefs();
  const pages = detail.plan?.pages ?? [];
  const [diffMode, setDiffMode] = useState<ReviewDiffMode>(() => {
    if (defaultDiffMode) return defaultDiffMode;
    if (scope !== null) return "worker";
    return "run";
  });
  const [selectedTurn, setSelectedTurn] = useState<number | null>(() => controlledTurn ?? null);
  const [turnCheckpoints, setTurnCheckpoints] = useState<TurnCheckpointInfo[]>([]);
  const [turnUnavailable, setTurnUnavailable] = useState<string | null>(null);
  const [diffRevision, setDiffRevision] = useState<string | null>(null);
  const [rawDiff, setRawDiff] = useState<string>("");
  const narrow = useNarrow();
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [find, setFind] = useState("");
  const [showAllFiles, setShowAllFiles] = useState<Set<string>>(() => new Set());
  const [expandedFiles, setExpandedFiles] = useState<Record<string, boolean>>({});
  const [showTools, setShowTools] = useState(false);
  const [showPreview, setShowPreview] = useState(false);

  // Sync external turn selection (e.g. clicking "View turn N changes" on a chat turn).
  useEffect(() => {
    if (controlledTurn !== undefined && controlledTurn !== null) {
      setSelectedTurn(controlledTurn);
      setDiffMode("turn");
    }
  }, [controlledTurn]);

  useEffect(() => {
    if (defaultDiffMode) {
      setDiffMode(defaultDiffMode);
    }
  }, [defaultDiffMode]);

  useEffect(() => {
    if (scope !== null && diffMode === "run") {
      setDiffMode("worker");
    }
  }, [scope, diffMode]);

  // ReviewLens 2.0: Layers, Blast-Radius Graph, Hunk Accept/Revert, Inline Editor, Stacked PRs
  const [tour, setTour] = useState<ReviewTour | null>(null);
  const [activeLayer, setActiveLayer] = useState<string>("all");
  const [showBlastGraph, setShowBlastGraph] = useState(false);
  const [diffNonce, setDiffNonce] = useState(0);
  const [acceptedHunks, setAcceptedHunks] = useState<Set<string>>(() => new Set());
  const [editingFile, setEditingFile] = useState<string | null>(null);
  const [original, setOriginal] = useState("");
  const [editDraft, setEditDraft] = useState("");
  const [editLoading, setEditLoading] = useState(false);
  const [editSaving, setEditSaving] = useState(false);
  const [stackPreview, setStackPreview] = useState<StackLayerPlan[] | null>(null);
  const [deployOpen, setDeployOpen] = useState(false);

  // Inline comment composer anchored to a clicked diff line (O3 batched drafts)
  const [commentAt, setCommentAt] = useState<{ file: string; line: number } | null>(null);
  const [commentText, setCommentText] = useState("");
  const { comments, drafts, sending: sendingDrafts, addDraft, removeComment, toggleResolve, sendDrafts } = useReviewComments(id);

  // Ship actions
  const [prUrl, setPrUrl] = useState<string | null>(() => detail.pr_url ?? detail.flags?.pr_url ?? null);
  const [prStatus, setPrStatus] = useState<PrStatusReport | null>(null);
  const [prPrepOpen, setPrPrepOpen] = useState(false);
  const [prPrep, setPrPrep] = useState<PrPreparePayload | null>(null);
  const [prRemote, setPrRemote] = useState("");
  const [prBase, setPrBase] = useState("");
  const [prTargetRepo, setPrTargetRepo] = useState("");
  const [prDestBranch, setPrDestBranch] = useState("");
  const [prStaleErr, setPrStaleErr] = useState<{ reviewed: string; current: string } | null>(null);
  const [prSyncReport, setPrSyncReport] = useState<PrSyncReport | null>(null);
  const [reviewJob, setReviewJob] = useState<ReviewJob | null>(null);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [prWatch, setPrWatch] = useState(false);
  const [runLinks, setRunLinks] = useState<RunLinksPayload | null>(null);
  const [linkInput, setLinkInput] = useState("");
  const [linkError, setLinkError] = useState(false);
  const [linkRetry, setLinkRetry] = useState(0);

  useEffect(() => {
    let alive = true;
    setLinkError(false);
    api.runLinks(id).then((res) => { if (alive) setRunLinks(res); }).catch(() => { if (alive) setLinkError(true); });
    return () => { alive = false; };
  }, [id, linkRetry]);

  useEffect(() => {
    const knownUrl = detail.pr_url ?? detail.flags?.pr_url;
    if (knownUrl) setPrUrl(knownUrl);
  }, [detail.pr_url, detail.flags?.pr_url]);

  useEffect(() => {
    if (!ghReady || !detail.branch) return;
    let alive = true;
    api
      .prStatus(id)
      .then((res) => {
        if (!alive) return;
        setPrStatus(res);
        if (res.pr?.url || res.pr_url) setPrUrl(res.pr?.url ?? res.pr_url ?? null);
      })
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, [id, ghReady, detail.branch, detail.phase]);

  useEffect(() => {
    if (!detail.branch) return;
    api
      .prWatch(id)
      .then((res) => setPrWatch(res.watch.enabled))
      .catch(() => undefined);
  }, [id, detail.branch]);

  useEffect(() => {
    if (reviewJob?.status !== "running") return;
    const t = window.setInterval(() => {
      if (document.visibilityState !== "visible") return;
      void api
        .review(reviewJob.id)
        .then((next) => setReviewJob((prev) => (prev && JSON.stringify(prev) === JSON.stringify(next) ? prev : next)))
        .catch(() => undefined);
    }, 1500);
    return () => window.clearInterval(t);
  }, [reviewJob?.id, reviewJob?.status]);

  useEffect(() => {
    let alive = true;
    setLoading(true);
    setError(null);
    setTurnUnavailable(null);
    const activeWorker = scope ?? detail.pages[0]?.id ?? null;
    const req =
      diffMode === "turn"
        ? api.diff(id, "turn", selectedTurn !== null ? { turn: selectedTurn } : undefined)
        : diffMode === "worker" && activeWorker
          ? api.diff(id, "worker", { worker: activeWorker })
          : api.diff(id, "run");
    req
      .then((res) => {
        if (!alive) return;
        if (res.turns) setTurnCheckpoints(res.turns);
        if (diffMode === "turn" && res.turn !== undefined && selectedTurn === null) {
          setSelectedTurn(res.turn);
        }
        setDiffRevision(res.revision ?? res.after ?? null);
        if (res.available === false) {
          setRawDiff("");
          setTurnUnavailable(
            res.reason ?? "Turn-scoped diff is unavailable because checkpoints for this turn are missing.",
          );
        } else {
          setTurnUnavailable(null);
          setRawDiff(res.diff);
        }
      })
      .catch(() => {
        if (!alive) return;
        setRawDiff("");
        setError("Couldn’t load the changes for this run.");
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [id, scope, diffMode, selectedTurn, detail.phase, detail.pages.length, diffNonce]);

  useEffect(() => {
    let alive = true;
    api
      .checkpoints(id)
      .then((res) => {
        if (alive && res.turn_checkpoints) setTurnCheckpoints(res.turn_checkpoints);
      })
      .catch(() => undefined);
    return () => {
      alive = false;
    };
  }, [id, detail.phase, diffNonce]);

  useEffect(() => {
    let alive = true;
    api
      .reviewTour(id)
      .then((res) => {
        if (alive) setTour(res);
      })
      .catch(() => {
        if (alive) setTour(null);
      });
    return () => {
      alive = false;
    };
  }, [id, detail.phase, detail.pages.length, diffNonce]);

  const files = useMemo(() => parseDiff(rawDiff), [rawDiff]);
  const totalDiffLines = useMemo(() => files.reduce((n, f) => n + f.lines.length, 0), [files]);
  useEffect(() => {
    setExpandedFiles({});
  }, [rawDiff]);
  const tourByPath = useMemo(() => {
    const map = new Map<string, ReviewFileTour>();
    for (const f of tour?.files ?? []) map.set(f.path, f);
    return map;
  }, [tour]);
  const tourOrderByPath = useMemo(() => {
    const map = new Map<string, number>();
    (tour?.files ?? []).forEach((f, idx) => map.set(f.path, idx));
    return map;
  }, [tour]);
  const filteredFiles = useMemo(() => {
    const q = find.trim().toLowerCase();
    const list = files.filter((f) => {
      if (activeLayer !== "all") {
        const tf = tourByPath.get(f.path);
        if (tf && tf.layer !== activeLayer) return false;
      }
      if (!q) return true;
      return f.path.toLowerCase().includes(q) || f.lines.some((l) => l.text.toLowerCase().includes(q));
    });
    if (tourOrderByPath.size > 0) {
      return [...list].sort(
        (a, b) => (tourOrderByPath.get(a.path) ?? 9999) - (tourOrderByPath.get(b.path) ?? 9999),
      );
    }
    return list;
  }, [files, find, activeLayer, tourByPath, tourOrderByPath]);

  const ownerForFile = (filePath: string): string => {
    if (detail.mode === "agent") return "master";
    if (scope !== null) return `page:${scope}`;
    for (const p of pages) {
      if (globMatch(p.owned_glob, filePath)) return `page:${p.id}`;
    }
    return pages[0] ? `page:${pages[0].id}` : "master";
  };

  const viewedKey = (path: string) => `${id}:${path}`;
  const isFileViewed = (path: string, hash: string) => prefs.viewed[viewedKey(path)] === hash;
  const toggleFileViewed = (path: string, hash: string) => {
    const key = viewedKey(path);
    setPrefs((prev) => {
      const next = { ...prev.viewed };
      if (next[key] === hash) delete next[key];
      else next[key] = hash;
      return { viewed: next };
    });
  };

  const saveDraftComment = () => {
    if (!commentAt || !commentText.trim()) return;
    addDraft(commentAt.file, commentAt.line, commentText.trim(), ownerForFile(commentAt.file));
    setCommentAt(null);
    setCommentText("");
  };

  const attachLineToComposer = (filePath: string, lineNo: number, side: "new" | "old" | "context", excerpt?: string) => {
    if (!onAttachFeedback) return;
    onAttachFeedback({
      kind: "diff",
      path: filePath,
      revision: diffRevision,
      side,
      start_line: lineNo,
      end_line: lineNo,
      excerpt: excerpt?.slice(0, 600),
      note: commentText.trim() || undefined,
      owner: ownerForFile(filePath),
    });
    setCommentAt(null);
    setCommentText("");
    toast("Attached to message", `${filePath}:${lineNo}`, 2000);
  };

  const attachHunkToComposer = (filePath: string, allLines: DiffLine[], hunkIdx: number) => {
    if (!onAttachFeedback) return;
    const patch = buildSingleHunkPatch(filePath, allLines, hunkIdx);
    const { startLine, endLine, side } = hunkBounds(allLines, hunkIdx);
    onAttachFeedback({
      kind: "diff",
      path: filePath,
      revision: diffRevision,
      side,
      start_line: startLine,
      end_line: endLine,
      excerpt: patch.slice(0, 1800),
      owner: ownerForFile(filePath),
    });
    const range = startLine && endLine && endLine > startLine ? `:${startLine}-${endLine}` : startLine ? `:${startLine}` : "";
    toast("Attached diff hunk", `${filePath}${range}`, 2200);
  };

  const sendAllDrafts = async () => {
    try {
      const res = await sendDrafts();
      if (res.count > 0) {
        toast(
          `Sent ${res.owners} note${res.owners === 1 ? "" : "s"}`,
          `${res.count} comment${res.count === 1 ? "" : "s"} grouped by owning worker in one turn.`,
          3000,
        );
        onReload();
      }
    } catch {
      toast("Could not send review notes", "Check the project and try again.");
    }
  };

  const runReview = async () => {
    setBusyAction("review");
    try {
      const started = await api.reviewRun(id);
      const job = await api.review(started.id);
      setReviewJob(job);
      toast("Adversarial review started", `Review ${started.id}`, 2500);
    } catch {
      toast("Review failed to start", "Check the project and try again.");
    } finally {
      setBusyAction(null);
    }
  };

  const openPrPrepare = async () => {
    setPrPrepOpen(true);
    setPrStaleErr(null);
    try {
      const info = await api.prPrepare(id);
      setPrPrep(info);
      setPrRemote(info.prep?.remote || info.suggested_remote || info.remotes[0] || "");
      setPrBase(info.prep?.base_branch || info.suggested_base || info.branches[0] || "");
      setPrTargetRepo(info.prep?.target_repo || info.suggested_target_repo || "");
      setPrDestBranch(info.prep?.destination_branch || info.suggested_destination_branch || info.branch || "");
      if (info.stale_head && info.prep) {
        setPrStaleErr({ reviewed: info.prep.reviewed_head_sha, current: info.current_head_sha });
      }
    } catch (err) {
      toast("Could not load PR target", err instanceof Error ? err.message : String(err));
    }
  };

  const confirmPrReview = async () => {
    if (!prRemote || !prBase) {
      toast("Select remote and base branch first");
      return;
    }
    setBusyAction("pr-prep");
    try {
      const res = await api.savePrPrepare(id, {
        target_repo: prTargetRepo.trim() || undefined,
        remote: prRemote,
        base_branch: prBase,
        destination_branch: prDestBranch.trim() || undefined,
        draft: true,
      });
      setPrPrep((cur) => (cur ? { ...cur, prep: res.prep, stale_head: false } : cur));
      setPrStaleErr(null);
      toast("PR target confirmed", `${prRemote} → ${prBase} (${res.prep.reviewed_head_sha.slice(0, 7)})`, 2600);
    } catch (err) {
      toast("Could not save PR target", err instanceof Error ? err.message : String(err));
    } finally {
      setBusyAction(null);
    }
  };

  const draftPr = async (reReviewed = false) => {
    setBusyAction("pr");
    try {
      const res = await api.draftPr(id, {
        target_repo: prTargetRepo.trim() || undefined,
        remote: prRemote || undefined,
        base_branch: prBase || undefined,
        destination_branch: prDestBranch.trim() || undefined,
        expected_head_sha: prPrep?.prep?.reviewed_head_sha || prPrep?.current_head_sha || undefined,
        re_reviewed: reReviewed,
      });
      setPrUrl(res.url);
      setPrPrepOpen(false);
      setPrStaleErr(null);
      toast(res.reused ? "Reused existing PR" : "Draft PR created", res.url, 3500);
    } catch (err) {
      if (err instanceof ApiError && err.status === 409) {
        const b = err.body as Record<string, unknown> | null;
        if (b?.code === "stale_head") {
          setPrPrepOpen(true);
          setPrStaleErr({
            reviewed: String(b.reviewed_head_sha ?? ""),
            current: String(b.current_head_sha ?? ""),
          });
          toast("Head changed after review", "Inspect the updated diff and re-confirm before publishing.");
          return;
        }
      }
      toast("Could not draft PR", err instanceof Error ? err.message : "Check the project and try again.");
    } finally {
      setBusyAction(null);
    }
  };

  const syncPr = async () => {
    setBusyAction("pr-sync");
    try {
      const report = await api.prSync(id);
      setPrSyncReport(report);
      toast(
        "PR CI synced",
        report.failing_checks > 0
          ? `${report.failing_checks} failing check(s) routed to owning units`
          : `${report.checks.length} check(s) inspected`,
        3000,
      );
      if (report.queued_notes.length > 0) onReload();
    } catch {
      toast("PR sync failed", "Check the project and try again.");
    } finally {
      setBusyAction(null);
    }
  };

  const togglePrWatch = async () => {
    setBusyAction("pr-watch");
    const next = !prWatch;
    try {
      const res = await api.setPrWatch(id, next, next);
      setPrWatch(res.watch.enabled);
      toast(
        res.watch.enabled ? "PR CI Watch enabled" : "PR CI Watch paused",
        res.watch.enabled && res.watch.failing_checks > 0
          ? `${res.watch.failing_checks} failing check(s) queued for repair`
          : undefined,
        2800,
      );
      if (res.watch.synced_notes > 0) onReload();
    } catch {
      toast("PR watch update failed", "Check the project and try again.");
    } finally {
      setBusyAction(null);
    }
  };

  const previewOrPushStack = async (dryRun: boolean) => {
    setBusyAction(dryRun ? "stack-preview" : "stack-push");
    try {
      const res = await api.openStackedPrs(id, { draft: true, dry_run: dryRun });
      setStackPreview(res.layers);
      if (!dryRun) {
        const urls = res.layers.map((l) => l.url).filter(Boolean);
        toast("Stacked PRs opened", `${urls.length} PR(s) created in sequence`, 3500);
        if (urls[0]) setPrUrl(urls[0]);
      }
    } catch {
      toast("Stacked PRs failed", "Check the project and try again.");
    } finally {
      setBusyAction(null);
    }
  };

  const closeEditor = async () => {
    if (editLoading || editSaving) return false;
    if (editingFile && original !== editDraft && !await confirmDialog({
      title: "Discard unsaved changes?", body: `Your edits to ${editingFile} will be lost.`,
      confirmLabel: "Discard edits", danger: true,
    })) return false;
    setEditingFile(null);
    return true;
  };

  const startInlineEdit = async (filePath: string) => {
    if (!await closeEditor()) return;
    setEditingFile(filePath);
    setEditLoading(true);
    try {
      const res = await api.file(filePath);
      setOriginal(res.content);
      setEditDraft(res.content);
    } catch {
      toast("Could not open file for editing", "Check the project and try again.");
      setEditingFile(null);
    } finally {
      setEditLoading(false);
    }
  };

  const saveInlineEdit = async () => {
    if (!editingFile) return;
    setEditSaving(true);
    try {
      await api.saveFile(editingFile, editDraft);
      toast("File saved", editingFile, 2200);
      setEditingFile(null);
      setDiffNonce((n) => n + 1);
      onReload();
    } catch {
      toast("Could not save file", "Your edits are still here. Check file access and try again.");
    } finally {
      setEditSaving(false);
    }
  };

  const handleHunkAction = async (
    filePath: string,
    hunkKey: string,
    patch: string,
    action: "accept" | "revert",
  ) => {
    if (action === "accept") {
      setAcceptedHunks((prev) => {
        const next = new Set(prev);
        if (next.has(hunkKey)) next.delete(hunkKey);
        else next.add(hunkKey);
        return next;
      });
      return;
    }
    if (!await confirmDialog({
      title: "Revert these lines?", body: `This removes the selected change from ${filePath}.`,
      confirmLabel: "Revert lines", danger: true,
    })) return;
    setBusyAction(`hunk:${hunkKey}`);
    try {
      await api.applyRunHunk(id, { patch, action: "revert", path: filePath });
      toast("Hunk reverted", filePath, 2500);
      setDiffNonce((n) => n + 1);
      onReload();
    } catch {
      toast("Could not revert hunk", "Check the project and try again.");
    } finally {
      setBusyAction(null);
    }
  };

  const totalStat = diffStats?.total;
  const viewedCount = files.filter((f) => isFileViewed(f.path, f.hash)).length;

  return (
    <div className="review-studio" data-testid="review-lens">
      <header className="review-bar">
        <div className="review-bar-left">
          <div className="review-scope-switch" role="group" aria-label="Diff scope" data-testid="review-diff-scope">
            <button
              type="button"
              className={`ghost small ${diffMode === "turn" ? "on" : ""}`}
              aria-pressed={diffMode === "turn"}
              data-testid="diff-scope-turn"
              onClick={() => {
                setDiffMode("turn");
              }}
            >
              This turn
            </button>
            {detail.pages.length > 0 && (
              <button
                type="button"
                className={`ghost small ${diffMode === "worker" ? "on" : ""}`}
                aria-pressed={diffMode === "worker"}
                data-testid="diff-scope-worker"
                onClick={() => {
                  if (scope === null && detail.pages[0]) setScope(detail.pages[0].id);
                  setDiffMode("worker");
                }}
              >
                This worker
              </button>
            )}
            <button
              type="button"
              className={`ghost small ${diffMode === "run" ? "on" : ""}`}
              aria-pressed={diffMode === "run"}
              data-testid="diff-scope-run"
              onClick={() => {
                setScope(null);
                setDiffMode("run");
              }}
            >
              Whole run
            </button>
            {diffMode === "turn" && turnCheckpoints.length > 1 && (
              <select
                className="review-turn-select small"
                aria-label="Select turn"
                data-testid="diff-turn-select"
                value={selectedTurn ?? turnCheckpoints[turnCheckpoints.length - 1]?.turn ?? 1}
                onChange={(e) => setSelectedTurn(Number(e.target.value))}
              >
                {turnCheckpoints.map((tc) => (
                  <option key={tc.turn} value={tc.turn}>
                    Turn {tc.turn}{tc.has_turn_diff === false ? " (no diff)" : ""}
                  </option>
                ))}
              </select>
            )}
          </div>
          <span className="muted small">{viewedCount} of {files.length} viewed</span>
          <label className="review-search">
            <Search size={13} aria-hidden />
            <input
              type="text"
              value={find}
              onChange={(e) => setFind(e.target.value)}
              aria-label="Filter changes" placeholder="Find a file or line…"
            />
          </label>
        </div>

        <div className="review-bar-actions">
          {drafts.length > 0 && (
            <button
              type="button"
              className="primary small"
              data-testid="send-review-notes"
              disabled={sendingDrafts}
              onClick={() => void sendAllDrafts()}
            >
              <Send size={13} aria-hidden />{" "}
              {sendingDrafts
                ? "Sending…"
                : `Send ${new Set(drafts.map((d) => d.owner)).size} note${new Set(drafts.map((d) => d.owner)).size === 1 ? "" : "s"} (${drafts.length})`}
            </button>
          )}
          <DiffStyleToggle value={prefs.diffStyle} onChange={(diffStyle) => setPrefs({ diffStyle })} />
          <button type="button" className="small ghost" aria-expanded={showTools} onClick={() => setShowTools(!showTools)}>
            Review tools
          </button>
        </div>
      </header>
      {showTools && (
        <section className="review-tools" aria-label="Review tools">
          <div className="review-bar-actions">
            {tour && (
              <button
                type="button"
                className={`ghost small ${showBlastGraph ? "on" : ""}`}
                data-testid="toggle-blast-graph"
                onClick={() => setShowBlastGraph((v) => !v)}
              >
                <Network size={13} aria-hidden /> Impact ({tour.summary.total_impacted_files})
              </button>
            )}
            <button
              type="button"
              className={`ghost small ${showPreview ? "on" : ""}`}
              onClick={() => setShowPreview((v) => !v)}
            >
              <Eye size={13} aria-hidden /> Preview beside changes
            </button>
            <button type="button" className="small" disabled={busyAction !== null} onClick={() => void runReview()}>
              <ShieldCheck size={13} aria-hidden /> {busyAction === "review" ? "Starting…" : "Start review"}
            </button>
            {detail.branch && (
              <>
                <button type="button" className="ghost small" disabled={busyAction !== null} onClick={() => void syncPr()}>
                  <RefreshCw size={13} aria-hidden /> {busyAction === "pr-sync" ? "Syncing…" : "Refresh PR checks"}
                </button>
                <button
                  type="button"
                  className={`ghost small ${prWatch ? "on" : ""}`}
                  disabled={busyAction !== null}
                  onClick={() => void togglePrWatch()}
                  data-testid="pr-watch-btn"
                >
                  <RefreshCw size={13} aria-hidden /> {prWatch ? "Watching PR" : "Watch PR"}
                </button>
              </>
            )}
            {detail.phase === "done" && detail.branch && (
              <button
                type="button"
                className="ghost small"
                data-testid="stack-prs-btn"
                disabled={busyAction !== null}
                onClick={() => void previewOrPushStack(true)}
              >
                <Layers size={13} aria-hidden /> Plan stacked PRs
              </button>
            )}
            {detail.phase === "done" && (
              <button
                type="button"
                className={`ghost small ${deployOpen ? "on" : ""}`}
                data-testid="review-deploy-btn"
                onClick={() => setDeployOpen((v) => !v)}
                title="Deploy or publish this build"
              >
                <Rocket size={13} aria-hidden /> Deploy
              </button>
            )}
            {detail.phase === "done" && ghReady && detail.branch && !prUrl && (
              <button
                type="button"
                className="primary small"
                data-testid="review-prepare-pr"
                disabled={busyAction !== null}
                onClick={() => (prPrepOpen ? setPrPrepOpen(false) : void openPrPrepare())}
              >
                <GitPullRequest size={13} aria-hidden /> {busyAction === "pr" ? "Publishing…" : prPrepOpen ? "Close PR prep" : "Prepare PR"}
              </button>
            )}
            {prUrl && (
              <ExternalLink href={prUrl}>
                PR{prStatus?.pr?.number ? ` #${prStatus.pr.number}` : ""}
                {prStatus?.pr?.state ? ` (${prStatus.pr.state.toLowerCase()})` : ""}
              </ExternalLink>
            )}
          </div>
          {prPrepOpen && prPrep && (
            <div className="review-banner stack" data-testid="pr-prepare-panel" style={{ alignItems: "stretch", gap: 8 }}>
              <div className="row between gap wrap">
                <strong className="small">Publish pull request target</strong>
                <span className="mono small muted" data-testid="pr-prep-head">
                  head {prPrep.current_head_sha.slice(0, 8)}
                  {prPrep.prep?.reviewed_head_sha ? ` · reviewed ${prPrep.prep.reviewed_head_sha.slice(0, 8)}` : ""}
                </span>
              </div>
              <div className="row gap wrap">
                <label className="small row gap">
                  Remote
                  <select
                    aria-label="PR target remote"
                    data-testid="pr-prep-remote"
                    value={prRemote}
                    onChange={(e) => setPrRemote(e.target.value)}
                  >
                    <option value="">Select remote…</option>
                    {prPrep.remotes.map((r) => (
                      <option key={r} value={r}>{r}</option>
                    ))}
                  </select>
                </label>
                <label className="small row gap">
                  Base branch
                  <input
                    aria-label="PR target base branch"
                    data-testid="pr-prep-base"
                    list="tm-pr-base-branches"
                    value={prBase}
                    onChange={(e) => setPrBase(e.target.value)}
                    placeholder="main"
                  />
                  <datalist id="tm-pr-base-branches">
                    {prPrep.branches.map((b) => (
                      <option key={b} value={b} />
                    ))}
                  </datalist>
                </label>
                <label className="small row gap">
                  Target repo
                  <input
                    aria-label="PR target repository"
                    data-testid="pr-prep-target-repo"
                    value={prTargetRepo}
                    onChange={(e) => setPrTargetRepo(e.target.value)}
                    placeholder="owner/repo"
                  />
                </label>
                <label className="small row gap">
                  Destination branch
                  <input
                    aria-label="PR destination branch"
                    data-testid="pr-prep-dest-branch"
                    value={prDestBranch}
                    onChange={(e) => setPrDestBranch(e.target.value)}
                    placeholder={prPrep.branch}
                  />
                </label>
                <button
                  type="button"
                  className="ghost small"
                  data-testid="pr-prep-confirm"
                  disabled={busyAction !== null || !prRemote || !prBase}
                  onClick={() => void confirmPrReview()}
                >
                  Confirm target & reviewed head
                </button>
                <button
                  type="button"
                  className="primary small"
                  data-testid="pr-prep-publish"
                  disabled={busyAction !== null || !prRemote || !prBase || !!prStaleErr}
                  onClick={() => void draftPr(false)}
                >
                  <GitPullRequest size={13} aria-hidden /> Publish draft PR
                </button>
              </div>
              {prStaleErr && (
                <div className="row gap wrap small err" data-testid="pr-stale-head-warning" role="alert">
                  <AlertTriangle size={14} aria-hidden />
                  <span>
                    Head changed after review ({prStaleErr.reviewed.slice(0, 8)} → {prStaleErr.current.slice(0, 8)}).
                    Re-review the updated diff before publishing.
                  </span>
                  <button
                    type="button"
                    className="small"
                    data-testid="pr-rereview-confirm"
                    disabled={busyAction !== null}
                    onClick={() => void confirmPrReview()}
                  >
                    Mark updated head reviewed
                  </button>
                </div>
              )}
            </div>
          )}
          <div className="review-banner" style={{ flexWrap: "wrap", gap: 8 }} data-testid="run-links-bar">
            {linkError && <span role="alert">Couldn’t load links. <button type="button" onClick={() => setLinkRetry((n) => n + 1)}>Retry</button></span>}
            {(runLinks?.pull_requests ?? []).map((pr) => (
              <span key={pr.url} className="row gap small">
                <ExternalLink href={pr.url}>
                  PR #{pr.number || "?"}
                  {pr.watching ? " · watching" : ""}
                </ExternalLink>
                <button
                  type="button"
                  className="icon"
                  aria-label={`Unlink PR #${pr.number}`}
                  onClick={() => void api.unlinkRunPr(id, { url: pr.url }).then(setRunLinks).catch(() => toast("Couldn’t remove this link. Try again."))}
                >
                  <X size={11} />
                </button>
              </span>
            ))}
            {(runLinks?.issues ?? []).map((iss) => (
              <span key={iss.url} className="row gap small">
                <ExternalLink href={iss.url}>
                  {iss.key}
                  {iss.state ? ` (${iss.state})` : ""}
                </ExternalLink>
                <button
                  type="button"
                  className="icon"
                  aria-label={`Unlink issue ${iss.key}`}
                  onClick={() => void api.unlinkRunIssue(id, iss.url).then(setRunLinks).catch(() => toast("Couldn’t remove this link. Try again."))}
                >
                  <X size={11} />
                </button>
              </span>
            ))}
            {(runLinks?.runs ?? []).map((lr) => (
              <span key={lr.run_id} className="row gap small">
                <a href={`/runs/${encodeURIComponent(lr.run_id)}`} className="mono">
                  {lr.relation}: {lr.run_id}
                </a>
                <button
                  type="button"
                  className="icon"
                  aria-label={`Unlink run ${lr.run_id}`}
                  onClick={() => void api.unlinkRunRun(id, lr.run_id).then(setRunLinks).catch(() => toast("Couldn’t remove this link. Try again."))}
                >
                  <X size={11} />
                </button>
              </span>
            ))}
            <form
              className="row"
              style={{ gap: 6, marginLeft: "auto" }}
              onSubmit={(e) => {
                e.preventDefault();
                const raw = linkInput.trim();
                if (!raw) return;
                const isRun = /^run-[A-Za-z0-9_-]+$/.test(raw);
                const isPr = /\/pull\/|\/merge_requests\/|\/pull-requests\/|\/pulls\//i.test(raw);
                const p = isRun
                  ? api.linkRunRun(id, { target_run: raw })
                  : isPr
                    ? api.linkRunPr(id, { url: raw })
                    : api.linkRunIssue(id, raw);
                void p
                  .then((res) => {
                    setRunLinks(res);
                    setLinkInput("");
                    toast(isRun ? "Linked run" : isPr ? "Linked pull request" : "Linked issue");
                  })
                  .catch(() => toast("Couldn’t add this link. Check the address or ID and try again."));
              }}
            >
              <input
                value={linkInput}
                onChange={(e) => setLinkInput(e.target.value)}
                aria-label="Link issue, pull request or run" placeholder="Issue, pull request or run ID"
                style={{ width: 240, minWidth: 0 }}
              />
              <button type="submit" className="ghost small" disabled={!linkInput.trim()}>Link</button>
            </form>
          </div>
        </section>
      )}

      {(prSyncReport || (prStatus && prStatus.checks.length > 0)) && (
        <div className="review-banner" data-testid="pr-sync-banner">
          <RefreshCw size={14} aria-hidden />
          <span>
            PR CI:{" "}
            <strong>{(prSyncReport?.checks ?? prStatus?.checks ?? []).length}</strong> check(s),{" "}
            <strong>
              {prSyncReport?.failing_checks ??
                (prStatus?.checks ?? []).filter((c) => /fail|error/i.test(c.state)).length}
            </strong>{" "}
            failing
            {(prSyncReport?.merge_readiness ?? prStatus?.merge_readiness) && (
              <>
                {" "}· merge readiness:{" "}
                <strong data-testid="pr-merge-readiness">
                  {(prSyncReport?.merge_readiness ?? prStatus?.merge_readiness)?.state === "ready"
                    ? "ready"
                    : (prSyncReport?.merge_readiness ?? prStatus?.merge_readiness)?.state === "blocked"
                      ? "blocked"
                      : "unknown (not green)"}
                </strong>
              </>
            )}
            {prSyncReport && prSyncReport.queued_notes.length > 0 && ` · woke run with ${prSyncReport.queued_notes.length} repair note(s)`}
          </span>
          <span className="grow" />
          {prSyncReport && (
            <button type="button" className="icon" onClick={() => setPrSyncReport(null)} aria-label="Dismiss PR sync">
              <X size={13} />
            </button>
          )}
        </div>
      )}

      {reviewJob && (
        <div className="review-banner">
          <ShieldCheck size={14} aria-hidden />
          <span>
            Review <strong className="mono">{reviewJob.id}</strong> ({reviewJob.status})
          </span>
          <button
            type="button"
            className="ghost small"
            onClick={() => navigate(`/reviews/${encodeURIComponent(reviewJob.id)}`)}
          >
            Inspect report
          </button>
        </div>
      )}

      {stackPreview && (
        <div className="review-banner review-stack-banner" data-testid="stack-prs-banner">
          <Layers size={14} aria-hidden />
          <div className="review-stack-list">
            <strong>Stacked PR Plan ({stackPreview.length} layer{stackPreview.length === 1 ? "" : "s"}):</strong>
            {stackPreview.map((layer) => (
              <span key={layer.branch} className="mono small">
                [{layer.index}] {layer.base} → {layer.branch} ({layer.files.length} file{layer.files.length === 1 ? "" : "s"})
                {layer.url ? (
                  <>
                    {" "}
                    <ExternalLink href={layer.url}>Open PR</ExternalLink>
                  </>
                ) : null}
              </span>
            ))}
          </div>
          <span className="grow" />
          {ghReady && !stackPreview.some((l) => l.url) && (
            <button
              type="button"
              className="primary small"
              disabled={busyAction !== null}
              onClick={() => void previewOrPushStack(false)}
            >
              {busyAction === "stack-push" ? "Pushing…" : "Push & Open Stack"}
            </button>
          )}
          <button type="button" className="icon" onClick={() => setStackPreview(null)} aria-label="Dismiss stack plan">
            <X size={13} />
          </button>
        </div>
      )}

      {deployOpen && (
        <section className="review-deploy-drawer" data-testid="review-deploy-drawer" aria-label="Deploy options">
          <div className="row between gap">
            <div className="row gap">
              <Rocket size={14} aria-hidden />
              <strong className="small">Ship this build</strong>
              <span className="muted small">Copy a 1-command publish recipe or launch preview portal</span>
            </div>
            <button type="button" className="icon" aria-label="Close deploy options" onClick={() => setDeployOpen(false)}>
              <X size={13} />
            </button>
          </div>
          <div className="review-deploy-grid">
            {[
              { id: "vercel", label: "Vercel Production", cmd: "npx vercel --prod" },
              { id: "cloudflare", label: "Cloudflare Pages", cmd: "npx wrangler pages deploy dist" },
              { id: "netlify", label: "Netlify Drop / Prod", cmd: "npx netlify deploy --prod" },
              { id: "selfhost", label: "Self-Host LAN / Tunnel", cmd: "taskmaster serve . --lan" },
            ].map((target) => (
              <div key={target.id} className="review-deploy-card">
                <div className="row between gap">
                  <span className="small strong">{target.label}</span>
                  <button
                    type="button"
                    className="ghost small"
                    onClick={() => {
                      void navigator.clipboard?.writeText(target.cmd).then(
                        () => toast("Deploy command copied", target.cmd, 2400),
                        () => toast("Could not copy command"),
                      );
                    }}
                  >
                    <Copy size={11} aria-hidden /> Copy
                  </button>
                </div>
                <code className="mono small">{target.cmd}</code>
              </div>
            ))}
          </div>
        </section>
      )}

      {!loading && files.length > 0 && (
        <section className="review-confidence-card" data-testid="review-confidence-card" aria-label="Change confidence summary">
          {(() => {
            const passed = detail.pages.filter((pg) => pg.state === "passed").length;
            const totalPages = detail.pages.length;
            const taintCount = tour?.taint_findings.length ?? 0;
            const supplyBlocked = tour ? !tour.supply_chain.allowed : false;
            const checks = detail.report?.checks ?? [];
            const verified = checks.filter((c) => c.status === "passed").length;
            const needsReview = taintCount > 0 || supplyBlocked || detail.phase === "failed" ||
              checks.some((c) => ["warning", "timeout", "failed", "waived"].includes(c.status));
            const verdict = needsReview ? "Needs review" : detail.merged ? "Merged" : "Changes";
            return (
              <div className="review-confidence-row">
                <strong>{verdict}</strong>
                <span className="small">
                  <strong>{files.length}</strong> file{files.length === 1 ? "" : "s"} changed
                  {totalStat ? (
                    <>
                      {" "}
                      (<span className="diff-add">+{totalStat.added}</span>{" "}
                      <span className="diff-del">-{totalStat.removed}</span>)
                    </>
                  ) : null}
                  {totalPages > 0 && ` · ${passed}/${totalPages} units passed`}
                  {checks.length ? ` · ${verified}/${checks.length} checks passed` : " · No check results recorded"}
                  {tour && ` · ${tour.summary.total_impacted_files} affected files`}
                  {taintCount > 0 && ` · ${taintCount} data flow warnings`}
                  {supplyBlocked && " · Dependency review required"}
                </span>
              </div>
            );
          })()}
        </section>
      )}

      {showBlastGraph && tour && (
        <section className="review-blast-panel" data-testid="blast-radius-panel">
          <div className="row between gap">
            <div className="row gap">
              <Network size={14} aria-hidden />
              <strong>.flow Blast-Radius & Risk Graph</strong>
              <span className="review-risk-pill" data-risk={tour.summary.max_risk}>
                risk: {tour.summary.max_risk}
              </span>
              <span className="muted small">
                {tour.summary.total_files} changed → {tour.summary.total_impacted_files} impacted file(s)
              </span>
              {tour.taint_findings.length > 0 && (
                <span className="review-risk-pill" data-risk="high">
                  <AlertTriangle size={11} aria-hidden /> {tour.taint_findings.length} taint
                </span>
              )}
              {!tour.supply_chain.allowed && (
                <span className="review-risk-pill" data-risk="critical">
                  Supply-chain flag ({tour.supply_chain.findings.length})
                </span>
              )}
            </div>
            <button type="button" className="icon" onClick={() => setShowBlastGraph(false)} aria-label="Close blast graph">
              <X size={13} />
            </button>
          </div>
          <div className="review-blast-grid">
            <div className="review-blast-col">
              <div className="review-rail-title">Changed ({tour.files.length})</div>
              {tour.files.slice(0, 12).map((f) => {
                const match = files.find((df) => df.path === f.path);
                return (
                  <a
                    key={f.path}
                    href={match ? `#rev-file-${match.hash}` : undefined}
                    className="review-blast-node is-changed"
                  >
                    <span className="mono clip">{f.path}</span>
                    <span className="review-risk-pill" data-risk={f.risk}>
                      {f.layer_label}
                    </span>
                  </a>
                );
              })}
            </div>
            <div className="review-blast-col">
              <div className="review-rail-title">Reverse-Dependency Edges ({tour.graph.edges.length})</div>
              {tour.graph.edges.length === 0 ? (
                <div className="muted small">No dependent files were found.</div>
              ) : (
                tour.graph.edges.slice(0, 14).map((edge, idx) => (
                  <div key={idx} className="review-blast-edge mono small">
                    <span className="clip">{edge.from.split("/").pop()}</span>
                    <span className="muted">──{edge.via}──▶</span>
                    <span className="clip">{edge.to}</span>
                  </div>
                ))
              )}
            </div>
          </div>
        </section>
      )}

      <div className={`review-body ${showPreview ? "with-preview" : ""}`}>
        {/* Left Layers, Unit & File Rail */}
        <details className="review-scopes" open={!narrow}>
          <summary>{scope ? `Changes in ${scope}` : "Browse changes"}</summary>
          <aside className="review-rail" aria-label="Diff scopes">
          {tour && tour.layers.length > 0 && (
            <div className="review-tour-block" data-testid="review-tour-layers">
              <div className="review-rail-title">Layers</div>
              <button
                type="button"
                className={`review-scope-btn ${activeLayer === "all" ? "on" : ""}`}
                onClick={() => setActiveLayer("all")}
              >
                <span>All layers</span>
                <span className="mono small">{tour.summary.total_files}</span>
              </button>
              {tour.layers.map((layer) => (
                <button
                  key={layer.id}
                  type="button"
                  className={`review-scope-btn ${activeLayer === layer.id ? "on" : ""}`}
                  onClick={() => setActiveLayer(layer.id)}
                >
                  <span className="row gap clip">
                    <span className="review-layer-step">{layer.order + 1}</span>
                    <span className="clip">{layer.label}</span>
                  </span>
                  <span className="mono small muted">{layer.files.length}</span>
                </button>
              ))}
            </div>
          )}

          <div className="review-rail-title">Units</div>
          <button
            type="button"
            className={`review-scope-btn ${diffMode === "run" && scope === null ? "on" : ""}`}
            onClick={() => {
              setScope(null);
              setDiffMode("run");
            }}
          >
            <span>All changes</span>
            {totalStat && <span className="mono small diff-add">+{totalStat.added}</span>}
          </button>
          {detail.pages.map((p) => {
            const stat = diffStats?.pages[p.id];
            return (
              <button
                key={p.id}
                type="button"
                aria-pressed={diffMode === "worker" && scope === p.id}
                className={`review-scope-btn ${diffMode === "worker" && scope === p.id ? "on" : ""}`}
                onClick={() => {
                  setScope(p.id);
                  setDiffMode("worker");
                }}
              >
                <span className="row gap">
                  <span className={`review-dot st-${p.state}`} />
                  <span className="clip">{p.id}</span>
                </span>
                {stat && (
                  <span className="mono small">
                    <span className="diff-add">+{stat.added}</span>
                  </span>
                )}
              </button>
            );
          })}

          {files.length > 0 && (
            <>
              <div className="review-rail-title">Changed Files</div>
              <div className="review-file-list">
                {files.map((f) => {
                  const isViewed = isFileViewed(f.path, f.hash);
                  return (
                    <SemanticLink
                      key={f.path}
                      kind="file"
                      variant="diff"
                      label={f.path.split("/").pop() ?? f.path}
                      meta={isViewed ? "viewed" : `+${f.added}`}
                      title={f.path}
                      className={`review-file-link ${isViewed ? "viewed" : ""}`}
                      onClick={() => {
                        setExpandedFiles((prev) => (prev[f.path] ? prev : { ...prev, [f.path]: true }));
                        document.getElementById(`rev-file-${f.hash}`)?.scrollIntoView({ behavior: "smooth", block: "start" });
                      }}
                    />
                  );
                })}
              </div>
            </>
          )}
          </aside>
        </details>

        {/* Center Unified Diff with Inline Line Comments */}
        <div className="review-diff-pane">
          {loading && <div className="muted small review-placeholder">Loading diff…</div>}
          {!loading && turnUnavailable && (
            <div className="review-placeholder review-turn-unavailable" data-testid="turn-diff-unavailable">
              <p className="review-unavailable-title">Turn-scoped diff unavailable</p>
              <p className="muted small">{turnUnavailable}</p>
              <div className="row gap" style={{ marginTop: 10 }}>
                <button
                  type="button"
                  className="ghost small"
                  data-testid="turn-diff-fallback-run"
                  onClick={() => {
                    setScope(null);
                    setDiffMode("run");
                  }}
                >
                  View whole run instead
                </button>
              </div>
            </div>
          )}
          {!loading && !turnUnavailable && error && <div role="alert" className="review-placeholder">
            {error} <button type="button" onClick={() => setDiffNonce((n) => n + 1)}>Retry</button>
          </div>}
          {!loading && !turnUnavailable && !error && filteredFiles.length === 0 && (
            <div className="muted small review-placeholder">
              {find
                ? "No changes match your search."
                : diffMode === "turn"
                  ? `No file changes were recorded in turn ${selectedTurn ?? ""}.`
                  : "No changes in this selection."}
            </div>
          )}

          {filteredFiles.map((file) => {
            const isViewed = isFileViewed(file.path, file.hash);
            const showAll = showAllFiles.has(file.path);
            const shownLines = showAll ? file.lines : file.lines.slice(0, 400);
            const fileTour = tourByPath.get(file.path);
            const isEditing = editingFile === file.path;
            const autoCollapsed = file.lines.length > AUTO_COLLAPSE_FILE_LINES || totalDiffLines > AUTO_COLLAPSE_TOTAL_LINES;
            const explicit = expandedFiles[file.path];
            const isCollapsed = !isEditing && (isViewed || (find.trim() ? false : explicit !== undefined ? !explicit : autoCollapsed));
            return (
              <article
                key={file.path}
                id={`rev-file-${file.hash}`}
                className={`review-file-card ${isViewed ? "is-viewed" : ""}`}
                style={{ contentVisibility: "auto", containIntrinsicBlockSize: "auto 320px" }}
              >
                <header className="review-file-head">
                  <div className="row gap clip review-file-meta">
                    {fileTour && (
                      <span className="review-layer-tag">{fileTour.layer_label}</span>
                    )}
                    <code className="mono">{file.path}</code>
                    <span className="mono small diff-add">+{file.added}</span>
                    {file.removed > 0 && <span className="mono small diff-del">-{file.removed}</span>}
                    {fileTour?.risk_badges.map((badge, bIdx) => (
                      <span
                        key={bIdx}
                        className="review-risk-pill"
                        data-risk={badge.severity}
                        title={badge.detail}
                      >
                        {badge.label}
                      </span>
                    ))}
                  </div>
                  <div className="row gap">
                    {!isViewed && !isEditing && (
                      <button
                        type="button"
                        className="ghost small"
                        aria-expanded={!isCollapsed}
                        onClick={() => setExpandedFiles((prev) => ({ ...prev, [file.path]: isCollapsed }))}
                      >
                        {isCollapsed ? `Expand (${file.lines.length} lines)` : "Collapse"}
                      </button>
                    )}
                    <button
                      type="button"
                      className={`ghost small ${isEditing ? "on" : ""}`}
                      data-testid="review-edit-file"
                      disabled={editLoading || editSaving}
                      onClick={() => {
                        if (isEditing) void closeEditor();
                        else void startInlineEdit(file.path);
                      }}
                    >
                      <Pencil size={12} aria-hidden /> {isEditing ? "Close" : "Edit"}
                    </button>
                    <button
                      type="button"
                      className={`ghost small ${isViewed ? "on" : ""}`}
                      onClick={() => toggleFileViewed(file.path, file.hash)}
                    >
                      <Check size={12} aria-hidden /> {isViewed ? "Viewed" : "Mark viewed"}
                    </button>
                  </div>
                </header>

                {isEditing && (
                  <div className="review-inline-editor" data-testid="review-inline-editor">
                    {editLoading ? (
                      <div className="muted small">Loading file…</div>
                    ) : (
                      <>
                        <textarea
                          className="review-inline-textarea mono"
                          aria-label={`Edit ${file.path}`}
                          readOnly={editSaving}
                          value={editDraft}
                          onChange={(e) => setEditDraft(e.target.value)}
                          spellCheck={false}
                        />
                        <div className="row between gap">
                          <span className="muted small">Saves to {file.path}.</span>
                          <div className="row gap">
                            <button type="button" className="ghost small" disabled={editSaving} onClick={() => void closeEditor()}>
                              Cancel
                            </button>
                            <button
                              type="button"
                              className="primary small"
                              data-testid="review-save-file"
                              disabled={editSaving}
                              onClick={() => void saveInlineEdit()}
                            >
                              <Save size={12} aria-hidden /> {editSaving ? "Saving…" : "Save file"}
                            </button>
                          </div>
                        </div>
                      </>
                    )}
                  </div>
                )}

                {!isCollapsed && !isEditing && (
                  <ReviewFileLines
                    filePath={file.path}
                    totalLines={file.lines.length}
                    allLines={file.lines}
                    shownLines={shownLines}
                    showAll={showAll}
                    diffStyle={prefs.diffStyle}
                    comments={comments}
                    commentAt={commentAt}
                    commentText={commentText}
                    ownerForFile={ownerForFile}
                    setCommentAt={setCommentAt}
                    setCommentText={setCommentText}
                    saveDraftComment={saveDraftComment}
                    removeComment={removeComment}
                    toggleResolve={toggleResolve}
                    acceptedHunks={acceptedHunks}
                    busyAction={busyAction}
                    onHunkAction={handleHunkAction}
                    onAttachHunk={onAttachFeedback ? (hunkIdx) => attachHunkToComposer(file.path, file.lines, hunkIdx) : undefined}
                    onAttachLine={onAttachFeedback ? (lineNo, side, excerpt) => attachLineToComposer(file.path, lineNo, side, excerpt) : undefined}
                    onShowAll={() => setShowAllFiles((prev) => new Set(prev).add(file.path))}
                  />
                )}
              </article>
            );
          })}
        </div>

        {/* Optional Split Live Preview */}
        {showPreview && (
          <aside className="review-preview-pane">
            <LivePreview
              id={id}
              detail={detail}
              onCapture={onCapture}
              route={previewRoute}
              onRouteChange={onPreviewRouteChange}
              onStatusChange={onPreviewStatusChange}
              autoStart
            />
          </aside>
        )}
      </div>
    </div>
  );
}

function buildSingleHunkPatch(filePath: string, allLines: DiffLine[], hunkIndex: number): string {
  const header = allLines[hunkIndex];
  if (!header || header.kind !== "hunk") return "";
  const out = [`--- a/${filePath}`, `+++ b/${filePath}`, header.text];
  for (let i = hunkIndex + 1; i < allLines.length; i++) {
    const ln = allLines[i]!;
    if (ln.kind === "hunk") break;
    const prefix = ln.kind === "add" ? "+" : ln.kind === "del" ? "-" : " ";
    out.push(`${prefix}${ln.text}`);
  }
  return `${out.join("\n")}\n`;
}

function hunkBounds(
  allLines: DiffLine[],
  hunkIndex: number,
): { startLine?: number; endLine?: number; side: "new" | "old" | "context" } {
  let minNew: number | undefined;
  let maxNew: number | undefined;
  let minOld: number | undefined;
  let maxOld: number | undefined;
  let hasAdd = false;
  let hasDel = false;
  for (let i = hunkIndex + 1; i < allLines.length; i++) {
    const ln = allLines[i]!;
    if (ln.kind === "hunk") break;
    if (ln.kind === "add") hasAdd = true;
    if (ln.kind === "del") hasDel = true;
    if (ln.new !== undefined) {
      minNew = minNew === undefined ? ln.new : Math.min(minNew, ln.new);
      maxNew = maxNew === undefined ? ln.new : Math.max(maxNew, ln.new);
    }
    if (ln.old !== undefined) {
      minOld = minOld === undefined ? ln.old : Math.min(minOld, ln.old);
      maxOld = maxOld === undefined ? ln.old : Math.max(maxOld, ln.old);
    }
  }
  if (minNew !== undefined) {
    return { startLine: minNew, endLine: maxNew ?? minNew, side: hasAdd ? "new" : "context" };
  }
  return { startLine: minOld, endLine: maxOld ?? minOld, side: hasDel ? "old" : "context" };
}

function ReviewFileLines({
  filePath,
  totalLines,
  allLines,
  shownLines,
  showAll,
  diffStyle,
  comments,
  commentAt,
  commentText,
  ownerForFile,
  setCommentAt,
  setCommentText,
  saveDraftComment,
  removeComment,
  toggleResolve,
  acceptedHunks,
  busyAction,
  onHunkAction,
  onAttachHunk,
  onAttachLine,
  onShowAll,
}: {
  filePath: string;
  totalLines: number;
  allLines: DiffLine[];
  shownLines: DiffLine[];
  showAll: boolean;
  diffStyle: DiffStyle;
  comments: ReviewComment[];
  commentAt: { file: string; line: number } | null;
  commentText: string;
  ownerForFile: (path: string) => string;
  setCommentAt: (next: { file: string; line: number } | null) => void;
  setCommentText: (text: string) => void;
  saveDraftComment: () => void;
  removeComment: (id: string) => void;
  toggleResolve: (id: string) => void;
  acceptedHunks: Set<string>;
  busyAction: string | null;
  onHunkAction: (filePath: string, hunkKey: string, patch: string, action: "accept" | "revert") => Promise<void>;
  onAttachHunk?: (hunkIdx: number) => void;
  onAttachLine?: (lineNo: number, side: "new" | "old" | "context", excerpt?: string) => void;
  onShowAll: () => void;
}) {
  const tokens = useDiffTokens(filePath, shownLines);
  const intra = useMemo(() => computeIntralineMap(shownLines), [shownLines]);
  const splitRows = useMemo(() => (diffStyle === "split" ? buildSplitRows(shownLines) : []), [shownLines, diffStyle]);

  const renderPinnedAndDraft = (lineNo: number | undefined, isCommenting: boolean) => {
    const pinned = lineNo ? comments.filter((c) => c.file === filePath && c.line === lineNo) : [];
    return (
      <>
        {pinned.map((q) => (
          <div key={q.id} className={`review-inline-comment review-pin is-${q.status}`}>
            <div className="row between gap">
              <span className="small">
                <strong className="mono">{q.status}</strong> → <span className="mono">{q.owner}</span>: {q.text}
              </span>
              {q.status === "draft" ? (
                <button type="button" className="ghost small" onClick={() => removeComment(q.id)}>
                  Remove
                </button>
              ) : (
                <button
                  type="button"
                  className="ghost small"
                  data-testid="resolve-review-comment"
                  onClick={() => toggleResolve(q.id)}
                >
                  {q.status === "resolved" ? "Reopen" : "Resolve"}
                </button>
              )}
            </div>
          </div>
        ))}
        {isCommenting && lineNo && (
          <div className="review-inline-comment">
            <div className="row between">
              <span className="small muted">
                Draft comment for <strong className="mono">{ownerForFile(filePath)}</strong> on{" "}
                <code className="mono">{filePath}:{lineNo}</code>
              </span>
              <button type="button" className="icon" onClick={() => setCommentAt(null)} aria-label="Close">
                <X size={13} />
              </button>
            </div>
            <div className="row gap">
              <input
                type="text"
                autoFocus
                value={commentText}
                onChange={(e) => setCommentText(e.target.value)}
                placeholder="Explain what should change on this line…"
                onKeyDown={(e) => {
                  if (e.key === "Enter") saveDraftComment();
                  if (e.key === "Escape") setCommentAt(null);
                }}
              />
              {onAttachLine && (
                <button
                  type="button"
                  className="ghost small"
                  data-testid="review-attach-line"
                  onClick={() => {
                    const matched = shownLines.find((l) => (l.new ?? l.old) === lineNo);
                    const side = matched?.kind === "del" ? "old" : matched?.kind === "add" ? "new" : "context";
                    onAttachLine(lineNo, side, matched?.text);
                  }}
                >
                  <Paperclip size={12} aria-hidden /> Attach to message
                </button>
              )}
              <button
                type="button"
                className="primary small"
                disabled={!commentText.trim()}
                onClick={saveDraftComment}
              >
                <Send size={12} aria-hidden /> Add draft
              </button>
            </div>
          </div>
        )}
      </>
    );
  };

  if (diffStyle === "split") {
    return (
      <div className="review-lines review-lines-split mono" data-diff-style="split">
        <table className="diff-split-table">
          <tbody>
            {splitRows.map((row, idx) => {
              if (row.kind === "hunk") {
                const hunkIdx = allLines.findIndex((l) => l.kind === "hunk" && l.text === row.hunkText);
                const hunkKey = `${filePath}:${hunkIdx}:${row.hunkText ?? ""}`;
                const accepted = acceptedHunks.has(hunkKey);
                return (
                  <tr key={idx} className="dl hunk">
                    <td colSpan={4} className="hunk">
                      <div className="review-hunk-bar">
                        <span>{row.hunkText}</span>
                        {hunkIdx >= 0 && (
                          <span className="review-hunk-actions">
                            {onAttachHunk && (
                              <button
                                type="button"
                                className="ghost small"
                                data-testid="review-attach-hunk"
                                onClick={() => onAttachHunk(hunkIdx)}
                              >
                                <Paperclip size={11} aria-hidden /> Attach
                              </button>
                            )}
                            <button
                              type="button"
                              className={`ghost small ${accepted ? "on" : ""}`}
                              onClick={() => void onHunkAction(filePath, hunkKey, "", "accept")}
                            >
                              <Check size={11} aria-hidden /> {accepted ? "Accepted" : "Accept"}
                            </button>
                            <button
                              type="button"
                              className="ghost small"
                              disabled={busyAction !== null}
                              onClick={() =>
                                void onHunkAction(
                                  filePath,
                                  hunkKey,
                                  buildSingleHunkPatch(filePath, allLines, hunkIdx),
                                  "revert",
                                )
                              }
                            >
                              <RotateCcw size={11} aria-hidden /> Revert
                            </button>
                          </span>
                        )}
                      </div>
                    </td>
                  </tr>
                );
              }
              const lineNo = row.right?.new ?? row.left?.old;
              const canComment = !!lineNo && (row.right?.kind === "add" || row.right?.kind === "ctx");
              const isCommenting = commentAt?.file === filePath && commentAt?.line === lineNo && canComment;
              const hasExtra = (lineNo ? comments.some((c) => c.file === filePath && c.line === lineNo) : false) || isCommenting;
              return (
                <Fragment key={idx}>
                  <tr className="dl-split-row">
                    <td className={`gutter ${row.left ? row.left.kind : "empty"}`}>{row.left?.old ?? ""}</td>
                    <td className={`code-cell split-half ${row.left ? row.left.kind : "empty"}`}>
                      {row.left && (
                        <>
                          <span className="sign">{row.left.kind === "del" ? "−" : " "}</span>
                          <DiffCodeText
                            text={row.left.text}
                            tokens={row.leftIdx !== undefined ? tokens?.get(row.leftIdx) : null}
                            intra={row.leftIdx !== undefined ? intra.get(row.leftIdx) : null}
                            kind={row.left.kind === "hunk" ? "ctx" : row.left.kind}
                          />
                        </>
                      )}
                    </td>
                    <td
                      className={`gutter split-mid ${row.right ? row.right.kind : "empty"} ${canComment ? "commentable" : ""}`}
                      title={canComment ? `Comment on ${filePath}:${lineNo}` : undefined}
                      onClick={() => {
                        if (!canComment || !lineNo) return;
                        setCommentAt({ file: filePath, line: lineNo });
                        setCommentText("");
                      }}
                    >
                      {row.right?.new ?? ""}
                    </td>
                    <td className={`code-cell split-half ${row.right ? row.right.kind : "empty"}`}>
                      {row.right && (
                        <>
                          <span className="sign">{row.right.kind === "add" ? "+" : " "}</span>
                          <DiffCodeText
                            text={row.right.text}
                            tokens={row.rightIdx !== undefined ? tokens?.get(row.rightIdx) : null}
                            intra={row.rightIdx !== undefined ? intra.get(row.rightIdx) : null}
                            kind={row.right.kind === "hunk" ? "ctx" : row.right.kind}
                          />
                        </>
                      )}
                    </td>
                  </tr>
                  {hasExtra && (
                    <tr>
                      <td colSpan={4}>{renderPinnedAndDraft(lineNo, isCommenting)}</td>
                    </tr>
                  )}
                </Fragment>
              );
            })}
          </tbody>
        </table>
        {totalLines > 400 && !showAll && (
          <div className="review-more-lines">
            <button type="button" className="ghost small" onClick={onShowAll}>
              Show all {totalLines} lines ({totalLines - 400} more)
            </button>
          </div>
        )}
      </div>
    );
  }

  return (
    <div className="review-lines mono" data-diff-style="unified">
      {shownLines.map((line, i) => {
        const lineNo = line.new ?? line.old;
        const isCommenting = commentAt?.file === filePath && commentAt?.line === lineNo && line.kind !== "hunk";
        return (
          <div key={i}>
            <div className={`review-line kind-${line.kind}`}>
              <button
                type="button"
                className="review-gutter"
                disabled={!lineNo || line.kind === "hunk"}
                title={lineNo ? `Comment on ${filePath}:${lineNo}` : undefined}
                onClick={() => {
                  if (!lineNo) return;
                  setCommentAt({ file: filePath, line: lineNo });
                  setCommentText("");
                }}
              >
                <span className="review-gutter-num">{lineNo ?? ""}</span>
                {lineNo && line.kind !== "hunk" && (
                  <MessageSquarePlus size={11} className="review-gutter-plus" aria-hidden />
                )}
              </button>
              <span className="review-sign">
                {line.kind === "add" ? "+" : line.kind === "del" ? "-" : line.kind === "hunk" ? "@@" : " "}
              </span>
              <span className="review-code">
                {line.kind === "hunk" ? (
                  <span className="review-hunk-bar">
                    <span>{line.text}</span>
                    <span className="review-hunk-actions">
                      {(() => {
                        const hunkKey = `${filePath}:${i}:${line.text}`;
                        const accepted = acceptedHunks.has(hunkKey);
                        return (
                          <>
                            {onAttachHunk && (
                              <button
                                type="button"
                                className="ghost small"
                                data-testid="review-attach-hunk"
                                onClick={() => onAttachHunk(i)}
                              >
                                <Paperclip size={11} aria-hidden /> Attach
                              </button>
                            )}
                            <button
                              type="button"
                              className={`ghost small ${accepted ? "on" : ""}`}
                              onClick={() => void onHunkAction(filePath, hunkKey, "", "accept")}
                            >
                              <Check size={11} aria-hidden /> {accepted ? "Accepted" : "Accept"}
                            </button>
                            <button
                              type="button"
                              className="ghost small"
                              disabled={busyAction !== null}
                              onClick={() =>
                                void onHunkAction(
                                  filePath,
                                  hunkKey,
                                  buildSingleHunkPatch(filePath, allLines, i),
                                  "revert",
                                )
                              }
                            >
                              <RotateCcw size={11} aria-hidden /> Revert
                            </button>
                          </>
                        );
                      })()}
                    </span>
                  </span>
                ) : (
                  <DiffCodeText text={line.text} tokens={tokens?.get(i)} intra={intra.get(i)} kind={line.kind} />
                )}
              </span>
            </div>
            {renderPinnedAndDraft(lineNo, isCommenting)}
          </div>
        );
      })}
      {totalLines > 400 && !showAll && (
        <div className="review-more-lines">
          <button type="button" className="ghost small" onClick={onShowAll}>
            Show all {totalLines} lines ({totalLines - 400} more)
          </button>
        </div>
      )}
    </div>
  );
}
