import { useEffect, useState } from "react";
import { Check, CircleDot, GitFork, History, Play, RotateCcw, X } from "lucide-react";
import { api, type Checkpoint, type RunDetail } from "../api";
import { usd } from "../format";
import { toast } from "../overlay";
import { navigate } from "../router";

interface StageDef {
  id: string;
  label: string;
  done: boolean;
  active: boolean;
  failed: boolean;
}

function deriveStages(detail: RunDetail): StageDef[] {
  const ph = detail.phase;
  const planDone = Boolean(detail.plan) && ph !== "planning";
  const building = ph === "building";
  const buildDone = ["reviewing", "verifying", "done"].includes(ph) || (ph === "failed" && detail.pages.some((p) => p.state === "passed"));
  const reviewing = ph === "reviewing";
  const reviewDone = ph === "verifying" || ph === "done";
  const verifying = ph === "verifying";
  const verifyDone = ph === "done";

  return [
    {
      id: "plan",
      label: "1. Plan",
      done: planDone,
      active: ph === "planning" || ph === "awaiting_approval",
      failed: ph === "failed" && !detail.plan,
    },
    {
      id: "build",
      label: "2. Build",
      done: buildDone,
      active: building,
      failed: ph === "failed" && !buildDone && Boolean(detail.plan),
    },
    {
      id: "review",
      label: "3. Review",
      done: reviewDone,
      active: reviewing,
      failed: false,
    },
    {
      id: "verify",
      label: "4. Verify",
      done: verifyDone,
      active: verifying,
      failed: ph === "failed" && buildDone,
    },
  ];
}

export function RunMilestones({
  id,
  detail,
  onApprove,
  onOpenReview,
  onReload,
}: {
  id: string;
  detail: RunDetail;
  onApprove: () => void;
  onOpenReview: () => void;
  onReload: () => void;
}) {
  const [cpOpen, setCpOpen] = useState(false);
  const [checkpoints, setCheckpoints] = useState<Checkpoint[]>([]);
  const [turnCheckpoints, setTurnCheckpoints] = useState<{ turn: number; commit: string }[]>([]);
  const [loadingCp, setLoadingCp] = useState(false);
  const [busyCp, setBusyCp] = useState<string | null>(null);

  const stages = deriveStages(detail);
  const passed = detail.pages.filter((p) => p.state === "passed").length;

  useEffect(() => {
    if (!cpOpen) return;
    let alive = true;
    setLoadingCp(true);
    Promise.all([
      api.checkpoints(id).catch(() => []),
      api.turnCheckpoints(id).catch(() => []),
    ])
      .then(([cps, turns]) => {
        if (!alive) return;
        setCheckpoints(cps);
        setTurnCheckpoints(turns);
      })
      .finally(() => {
        if (alive) setLoadingCp(false);
      });
    return () => {
      alive = false;
    };
  }, [cpOpen, id, detail.phase]);

  const forkFrom = async (sha: string, label: string) => {
    setBusyCp(`fork:${sha}`);
    try {
      const res = await api.forkRun(id, { checkpoint_sha: sha, yes: detail.mode === "agent" });
      toast("Branched from checkpoint", `${label} -> ${res.id}`, 2400);
      setCpOpen(false);
      navigate(`/runs/${encodeURIComponent(res.id)}`);
    } catch (err) {
      toast("Could not fork checkpoint", err instanceof Error ? err.message : String(err));
    } finally {
      setBusyCp(null);
    }
  };

  const rewindTo = async (turn: number) => {
    setBusyCp(`rewind:${turn}`);
    try {
      await api.rewind(id, turn, true);
      toast("Rewound workspace", `Restored files to turn ${turn}`, 2400);
      setCpOpen(false);
      onReload();
    } catch (err) {
      toast("Could not rewind turn", err instanceof Error ? err.message : String(err));
    } finally {
      setBusyCp(null);
    }
  };

  return (
    <div className="run-milestones-wrap" data-testid="run-milestones">
      <div className="run-milestones">
        <div className="run-stage-track" role="list" aria-label="Run stages">
          {stages.map((st) => (
            <span
              key={st.id}
              role="listitem"
              className={`run-stage-pill ${st.done ? "is-done" : st.active ? "is-active" : st.failed ? "is-fail" : ""}`}
            >
              {st.done ? (
                <Check size={11} strokeWidth={2.2} aria-hidden />
              ) : st.active ? (
                <CircleDot size={11} strokeWidth={2} aria-hidden />
              ) : null}
              <span>{st.label}</span>
            </span>
          ))}
        </div>

        <div className="run-milestone-meta">
          {detail.pages.length > 0 && (
            <span className="mono small muted">
              {passed}/{detail.pages.length} passed
            </span>
          )}
          {detail.spent.cost_usd > 0 && <span className="mono small muted">{usd(detail.spent.cost_usd)}</span>}
          <button
            type="button"
            className={`ghost small ${cpOpen ? "on" : ""}`}
            data-testid="run-checkpoints-btn"
            aria-expanded={cpOpen}
            onClick={() => setCpOpen((v) => !v)}
            title="Inspect saved git checkpoints and time-travel"
          >
            <History size={12} aria-hidden /> Checkpoints
          </button>
          {detail.phase === "awaiting_approval" && (
            <button type="button" className="primary small" onClick={onApprove} data-testid="milestone-approve-btn">
              <Play size={11} aria-hidden /> Approve &amp; Build
            </button>
          )}
          {detail.phase === "done" && (
            <button type="button" className="ghost small" onClick={onOpenReview} data-testid="milestone-review-btn">
              Review &amp; Ship
            </button>
          )}
        </div>
      </div>

      {cpOpen && (
        <div className="run-cp-drawer" data-testid="run-checkpoints-drawer">
          <div className="run-cp-head">
            <strong className="small">Time-travel checkpoints</strong>
            <button type="button" className="icon" aria-label="Close checkpoints" onClick={() => setCpOpen(false)}>
              <X size={13} />
            </button>
          </div>
          {loadingCp ? (
            <div className="muted small">Loading checkpoints…</div>
          ) : checkpoints.length === 0 && turnCheckpoints.length === 0 ? (
            <div className="muted small">Checkpoints appear here once turns or phases lock files.</div>
          ) : (
            <div className="run-cp-list">
              {turnCheckpoints.map((tc) => (
                <div key={`t-${tc.turn}`} className="run-cp-row">
                  <span className="mono small">Turn {tc.turn}</span>
                  <span className="mono small muted">{tc.commit.slice(0, 7)}</span>
                  <span className="grow" />
                  <button
                    type="button"
                    className="ghost small"
                    disabled={busyCp !== null || detail.active}
                    onClick={() => void rewindTo(tc.turn)}
                  >
                    <RotateCcw size={11} aria-hidden /> Restore tree
                  </button>
                </div>
              ))}
              {checkpoints.map((cp) => (
                <div key={cp.sha} className="run-cp-row">
                  <span className="small strong">{cp.label}</span>
                  <span className="mono small muted">{cp.short_sha}</span>
                  <span className="grow" />
                  <button
                    type="button"
                    className="ghost small"
                    disabled={busyCp !== null}
                    onClick={() => void forkFrom(cp.sha, cp.label)}
                  >
                    <GitFork size={11} aria-hidden /> Fork from here
                  </button>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
