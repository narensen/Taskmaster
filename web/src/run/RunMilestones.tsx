import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { GitFork, History, RotateCcw, X } from "lucide-react";
import { api, type RunDetail } from "../api";
import { usd } from "../format";
import { confirmDialog, toast } from "../overlay";
import { navigate } from "../router";

export function RunMilestones({ id, detail, onReload }: { id: string; detail: RunDetail; onReload: () => void }) {
  const [open, setOpen] = useState(false);
  const [selection, setSelection] = useState("");
  const [note, setNote] = useState("");
  const [budget, setBudget] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  // One read for both kinds of checkpoint per open drawer or phase change.
  const history = useQuery({
    queryKey: ["run-checkpoints", id, detail.phase],
    queryFn: () => api.checkpoints(id),
    enabled: open, retry: false, staleTime: 0, gcTime: 0,
  });
  const checkpoints = history.data?.checkpoints ?? [];
  const turns = history.data?.turn_checkpoints ?? [];
  const selected = checkpoints.find((cp) => cp.sha === selection);
  const passed = detail.pages.filter((p) => p.state === "passed").length;

  const fork = async () => {
    if (busy || (selection && !selected)) return;
    setBusy(true);
    setError("");
    try {
      const res = await api.forkRun(id, {
        yes: detail.mode === "agent",
        checkpoint_sha: selected?.sha,
        max_cost_usd: budget ? Number(budget) : undefined,
        note: note.trim() || undefined,
      });
      navigate(`/runs/${encodeURIComponent(res.id)}`);
    } catch {
      setError("Couldn’t create the new run. Your choices are still here. Try again.");
    } finally {
      setBusy(false);
    }
  };

  const restore = async (turn: number) => {
    if (busy || detail.active || !await confirmDialog({
      title: `Restore turn ${turn}?`,
      body: "This replaces the working files and removes later activity from this run. Fork from a checkpoint to keep both versions.",
      confirmLabel: "Restore turn", danger: true,
    })) return;
    setBusy(true);
    setError("");
    try {
      await api.rewind(id, turn, true);
      setSelection("");
      setOpen(false);
      onReload();
      toast(`Restored turn ${turn}`);
    } catch {
      setError("Couldn’t restore this turn. Check that the run has stopped and try again.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="run-milestones-wrap" data-testid="run-milestones">
      <div className="run-milestones">
        <span className="muted small">
          {detail.pages.length > 0 && `${passed} of ${detail.pages.length} units passed`}
          {detail.spent.cost_usd > 0 && `${detail.pages.length ? " · " : ""}${usd(detail.spent.cost_usd)} spent`}
        </span>
        <button type="button" className="ghost small" data-testid="run-checkpoints-btn"
          aria-expanded={open} onClick={() => setOpen(!open)}>
          <History size={14} aria-hidden /> Checkpoints
        </button>
      </div>
      {open && (
        <section className="run-cp-drawer" data-testid="run-checkpoints-drawer" aria-label="Checkpoints">
          <div className="run-cp-head">
            <strong>Checkpoints</strong>
            <button type="button" className="icon" aria-label="Close checkpoints" onClick={() => setOpen(false)}><X size={15} /></button>
          </div>
          {history.isError ? (
            <div role="alert">Couldn’t load checkpoints. <button type="button" onClick={() => void history.refetch()}>Retry</button></div>
          ) : history.isPending ? <p role="status">Loading checkpoints…</p> : (
            <>
              {!checkpoints.length && !turns.length && <p className="muted small">No saved checkpoints. You can still fork the current run.</p>}
              <form className="run-fork" onSubmit={(event) => { event.preventDefault(); void fork(); }}>
                <label>Start from
                  <select value={selection} onChange={(event) => setSelection(event.target.value)}>
                    <option value="">Current run</option>
                    {checkpoints.map((cp) => (
                      <option key={cp.sha} value={cp.sha}>{cp.label} · {cp.short_sha}{cp.model && ` · ${cp.model}`}</option>
                    ))}
                  </select>
                </label>
                <label>Instructions (optional)
                  <input value={note} onChange={(event) => setNote(event.target.value)} />
                </label>
                <label>Budget in USD (optional)
                  <input type="number" min="0.01" step="0.01" value={budget} onChange={(event) => setBudget(event.target.value)} />
                </label>
                <button type="submit" className="primary small" data-testid="fork-run-btn" disabled={busy || (!!selection && !selected)}>
                  <GitFork size={13} aria-hidden /> Fork run
                </button>
              </form>
              {turns.map(({ turn, commit }) => (
                <div key={turn} className="run-cp-row">
                  <span>Turn {turn}</span>
                  <span className="mono muted">{commit.slice(0, 7)}</span>
                  <span className="grow" />
                  <button type="button" className="ghost small" disabled={busy || detail.active} onClick={() => void restore(turn)}>
                    <RotateCcw size={12} aria-hidden /> Restore turn
                  </button>
                </div>
              ))}
            </>
          )}
          {error && <p role="alert">{error}</p>}
        </section>
      )}
    </div>
  );
}
