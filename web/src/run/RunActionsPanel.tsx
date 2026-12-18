import { useCallback, useEffect, useRef, useState } from "react";
import { AlertTriangle, ExternalLink, Paperclip, Play, RefreshCw, ShieldAlert, Square } from "lucide-react";
import {
  api,
  ApiError,
  type FeedbackContextItem,
  type ResolvedRunAction,
  type RunActionProcess,
  type RunActionsPayload,
} from "../api";
import { toast } from "../overlay";
import { redactTerminalOutput } from "../terminal/RunTerminalPane";
import { TerminalSession, type TerminalSessionHandle } from "../terminal/Xterm";

interface ApprovalPrompt {
  action_id: string;
  name: string;
  command: string;
  cwd: string;
  hash: string;
}

export function RunActionsPanel({
  runId,
  workerId,
  repoId,
  repoName,
  onOpenPreviewUrl,
  onAttachFeedback,
}: {
  runId: string;
  workerId?: string | null;
  repoId?: string | null;
  repoName?: string | null;
  onOpenPreviewUrl?: (url: string) => void;
  onAttachFeedback?: (item: FeedbackContextItem) => void;
}) {
  const [data, setData] = useState<RunActionsPayload | null>(null);
  const [fallbackRoot, setFallbackRoot] = useState(false);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [approval, setApproval] = useState<ApprovalPrompt | null>(null);
  const [selectedProcId, setSelectedProcId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const termRef = useRef<TerminalSessionHandle | null>(null);
  const autoOpenedRef = useRef<Set<string>>(new Set());

  const load = useCallback(async () => {
    try {
      const next = await api.runActions(runId, {
        worker_id: workerId ?? undefined,
        repo_id: repoId ?? undefined,
        fallback_project_root: fallbackRoot,
      });
      setData((prev) => (prev && JSON.stringify(prev) === JSON.stringify(next) ? prev : next));
      setError(null);
      setSelectedProcId((cur) => {
        if (cur && next.processes.some((p) => p.id === cur)) return cur;
        return next.processes[0]?.id ?? null;
      });
      for (const proc of next.processes) {
        if (
          proc.kind === "long_lived" &&
          proc.alive &&
          proc.auto_open_preview &&
          proc.url_ready &&
          proc.ready_url &&
          !autoOpenedRef.current.has(proc.id)
        ) {
          autoOpenedRef.current.add(proc.id);
          onOpenPreviewUrl?.(proc.ready_url);
        }
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not load run actions.");
    }
  }, [runId, workerId, repoId, fallbackRoot, onOpenPreviewUrl]);

  useEffect(() => {
    setFallbackRoot(false);
    setApproval(null);
  }, [runId, workerId, repoId]);

  useEffect(() => {
    void load();
  }, [load]);

  const hasLive = data?.processes.some((p) => p.alive) ?? false;
  useEffect(() => {
    if (!hasLive) return;
    const timer = window.setInterval(() => {
      if (document.visibilityState === "visible") void load();
    }, 2000);
    return () => window.clearInterval(timer);
  }, [hasLive, load]);

  const launchAction = async (action: ResolvedRunAction, approvedHash?: string) => {
    setBusyId(action.id);
    setError(null);
    try {
      const res = await api.startRunAction(runId, action.id, {
        worker_id: workerId ?? undefined,
        repo_id: repoId ?? undefined,
        fallback_project_root: fallbackRoot,
        approved_hash: approvedHash,
      });
      setApproval(null);
      setSelectedProcId(res.process.id);
      await load();
      if (
        res.process.kind === "long_lived" &&
        res.process.auto_open_preview &&
        res.process.url_ready &&
        res.process.ready_url
      ) {
        autoOpenedRef.current.add(res.process.id);
        onOpenPreviewUrl?.(res.process.ready_url);
      }
    } catch (err) {
      if (err instanceof ApiError && err.status === 409) {
        const body = err.body as Record<string, unknown> | null;
        if (body?.code === "approval_required") {
          setApproval({
            action_id: String(body.action_id ?? action.id),
            name: String(body.name ?? action.name),
            command: String(body.command ?? action.command),
            cwd: String(body.cwd ?? data?.target?.cwd ?? ""),
            hash: String(body.hash ?? action.hash),
          });
          return;
        }
      }
      setError(err instanceof Error ? err.message : "Could not start action.");
    } finally {
      setBusyId(null);
    }
  };

  const stopProcess = async (proc: RunActionProcess) => {
    setBusyId(proc.id);
    try {
      await api.stopRunActionProcess(runId, proc.id);
      await load();
    } catch (err) {
      toast("Could not stop process", err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  const finiteProcs = (data?.processes ?? []).filter((p) => p.kind !== "long_lived");
  const longLivedProcs = (data?.processes ?? []).filter((p) => p.kind === "long_lived");
  const activeProc = (data?.processes ?? []).find((p) => p.id === selectedProcId) ?? null;

  const attachProcOutput = () => {
    if (!onAttachFeedback || !activeProc) return;
    const raw =
      termRef.current?.getSelection().trim() || termRef.current?.getRecentOutput(40).trim() || "";
    if (!raw) {
      toast("No action output yet", "Wait for output or select lines in the log.");
      return;
    }
    const { text, redacted } = redactTerminalOutput(raw);
    onAttachFeedback({
      kind: "terminal",
      terminal_id: activeProc.id,
      run_id: runId,
      worker_id: workerId ?? undefined,
      repo_id: repoId ?? undefined,
      repo_name: repoName ?? undefined,
      cwd: activeProc.cwd,
      excerpt: text,
      note: activeProc.action_name
        ? `${activeProc.action_name}${activeProc.code !== null && activeProc.code !== undefined ? ` (exit ${activeProc.code})` : ""}`
        : undefined,
      redacted,
    });
    toast("Attached action output", redacted ? "Secrets were redacted before attaching." : "Added to your message.", 2200);
  };

  if (!data && !error) {
    return (
      <div className="run-actions-panel small muted" data-testid="run-actions-panel">
        Loading worktree actions…
      </div>
    );
  }

  return (
    <section className="run-actions-panel stack" data-testid="run-actions-panel" aria-label="Worktree test, preview and project actions">
      <div className="row between gap wrap">
        <div className="row gap wrap">
          <strong className="small">Worktree actions</strong>
          {data?.target && (
            <span className="mono small muted clip" data-testid="actions-target-cwd" title={data.target.cwd}>
              {data.target.cwd} ({data.target.source})
            </span>
          )}
        </div>
        <button type="button" className="ghost small" onClick={() => void load()} title="Refresh actions">
          <RefreshCw size={12} aria-hidden /> Refresh
        </button>
      </div>

      {data?.worktree_missing && !fallbackRoot && (
        <div className="run-actions-callout" data-testid="actions-worktree-missing">
          <AlertTriangle size={14} aria-hidden />
          <div className="stack">
            <span className="small">{data.worktree_missing.error}</span>
            <span className="mono small muted">{data.worktree_missing.expected_cwd}</span>
            <button
              type="button"
              className="small"
              data-testid="actions-fallback-root"
              onClick={() => setFallbackRoot(true)}
            >
              Run in project root instead
            </button>
          </div>
        </div>
      )}

      {(data?.warnings ?? []).length > 0 && (
        <div className="small muted" data-testid="actions-config-warnings">
          {data!.warnings.map((w, i) => (
            <div key={i}>Config notice: {w}</div>
          ))}
        </div>
      )}

      {error && <div className="small err" role="alert">{error}</div>}

      <div className="row gap wrap" data-testid="run-actions-buttons">
        {(data?.actions ?? []).length === 0 ? (
          <span className="small muted">No test, preview, or project actions configured yet.</span>
        ) : (
          data!.actions.map((act) => (
            <button
              key={act.id}
              type="button"
              className="ghost small"
              data-testid={`run-action-btn-${act.id}`}
              disabled={busyId === act.id || (!!data?.worktree_missing && !fallbackRoot)}
              onClick={() => void launchAction(act)}
              title={`${act.command}${act.trusted ? "" : " (requires approval)"}`}
            >
              <Play size={12} aria-hidden /> {act.name}
              {act.kind === "long_lived" ? " · server" : ""}
              {!act.trusted ? " · approve" : ""}
            </button>
          ))
        )}
      </div>

      {approval && (
        <div className="run-actions-approval stack" data-testid="action-approval-card">
          <div className="row gap">
            <ShieldAlert size={14} aria-hidden />
            <strong className="small">Approve {approval.name} before running</strong>
          </div>
          <div className="small muted">
            Worktree: <code className="mono" data-testid="approval-cwd">{approval.cwd}</code>
          </div>
          <pre className="mono small" data-testid="approval-command">{approval.command}</pre>
          <div className="row gap">
            <button
              type="button"
              className="primary small"
              data-testid="approval-confirm"
              disabled={busyId === approval.action_id}
              onClick={() => {
                const match = data?.actions.find((a) => a.id === approval.action_id);
                if (match) void launchAction(match, approval.hash);
              }}
            >
              Trust and run
            </button>
            <button type="button" className="ghost small" onClick={() => setApproval(null)}>
              Cancel
            </button>
          </div>
        </div>
      )}

      {longLivedProcs.length > 0 && (
        <div className="stack" data-testid="long-lived-processes">
          <span className="small muted">Previews & background services</span>
          {longLivedProcs.map((proc) => (
            <div key={proc.id} className="row between gap wrap run-action-proc-row" data-testid={`action-proc-${proc.id}`}>
              <button
                type="button"
                className={`ghost small ${selectedProcId === proc.id ? "on" : ""}`}
                onClick={() => setSelectedProcId(proc.id)}
              >
                {proc.action_name ?? proc.action_id} · {proc.alive ? "running" : `exited${proc.code !== null && proc.code !== undefined ? ` (${proc.code})` : ""}`}
              </button>
              <div className="row gap">
                {proc.url_ready && proc.ready_url ? (
                  <button
                    type="button"
                    className="ghost small mono"
                    data-testid={`action-proc-url-${proc.id}`}
                    onClick={() => {
                      if (onOpenPreviewUrl) onOpenPreviewUrl(proc.ready_url!);
                      else window.open(proc.ready_url!, "_blank", "noopener,noreferrer");
                    }}
                  >
                    <ExternalLink size={12} aria-hidden /> {proc.ready_url}
                  </button>
                ) : proc.alive && proc.target_url ? (
                  <span className="small muted mono" data-testid={`action-proc-waiting-${proc.id}`}>
                    waiting for {proc.target_url}…
                  </span>
                ) : null}
                {proc.alive && (
                  <button
                    type="button"
                    className="ghost small"
                    data-testid={`action-proc-stop-${proc.id}`}
                    disabled={busyId === proc.id}
                    onClick={() => void stopProcess(proc)}
                  >
                    <Square size={11} aria-hidden /> Stop
                  </button>
                )}
              </div>
            </div>
          ))}
        </div>
      )}

      {finiteProcs.length > 0 && (
        <div className="stack" data-testid="finite-processes">
          <span className="small muted">Tests & scripts</span>
          {finiteProcs.map((proc) => (
            <div key={proc.id} className="row between gap wrap run-action-proc-row" data-testid={`action-proc-${proc.id}`}>
              <button
                type="button"
                className={`ghost small ${selectedProcId === proc.id ? "on" : ""}`}
                onClick={() => setSelectedProcId(proc.id)}
              >
                {proc.action_name ?? proc.action_id} ·{" "}
                <span data-testid={`action-proc-status-${proc.id}`}>
                  {proc.alive
                    ? "running"
                    : proc.code === 0
                      ? "passed (exit 0)"
                      : proc.code !== null && proc.code !== undefined
                        ? `failed (exit ${proc.code})`
                        : "stopped"}
                </span>
              </button>
              {proc.alive && (
                <button
                  type="button"
                  className="ghost small"
                  data-testid={`action-proc-stop-${proc.id}`}
                  disabled={busyId === proc.id}
                  onClick={() => void stopProcess(proc)}
                >
                  <Square size={11} aria-hidden /> Stop
                </button>
              )}
            </div>
          ))}
        </div>
      )}

      {activeProc && (
        <div className="run-action-pty" data-testid="action-pty-viewer">
          <div className="row between gap">
            <span className="mono small muted clip" title={activeProc.command ?? ""}>
              {activeProc.action_name}: {activeProc.command} ({activeProc.cwd})
            </span>
            {onAttachFeedback && (
              <button type="button" className="ghost small" onClick={attachProcOutput}>
                <Paperclip size={12} aria-hidden /> Attach output
              </button>
            )}
          </div>
          <div className="run-action-pty-body">
            <TerminalSession
              key={activeProc.id}
              id={activeProc.id}
              active={false}
              handleRef={termRef}
              onExit={() => void load()}
            />
          </div>
        </div>
      )}
    </section>
  );
}
