import { memo, useEffect, useMemo, useRef, useState } from "react";
import { ChevronRight } from "lucide-react";
import type { ComputerSession } from "../../api";
import { useSessionStreamText, useSessionStreamThought } from "../store/clientStore";
import { formatElapsed, humanizeStep, streamedText, withoutSilentWord } from "../store/humanize";
import { Cloud, ThoughtLine } from "./ThoughtCloud";
import { NextMarkdown } from "../ui/NextMarkdown";

/** 1 tick/sec per active turn while visible (typically 0-1); updates only its own text node. */
const ElapsedClock = memo(function ElapsedClock({ startUnix }: { startUnix: number }) {
  const spanRef = useRef<HTMLSpanElement>(null);

  useEffect(() => {
    const el = spanRef.current;
    if (!el) return;
    const paint = () => {
      const next = formatElapsed(Math.floor(Date.now() / 1000) - startUnix);
      if (el.textContent !== next) el.textContent = next;
    };
    let timer: number | null = null;
    const sync = () => {
      if (document.hidden) {
        if (timer !== null) {
          window.clearInterval(timer);
          timer = null;
        }
        return;
      }
      paint();
      if (timer === null) timer = window.setInterval(paint, 1000);
    };
    sync();
    document.addEventListener("visibilitychange", sync);
    return () => {
      document.removeEventListener("visibilitychange", sync);
      if (timer !== null) window.clearInterval(timer);
    };
  }, [startUnix]);

  return (
    <span ref={spanRef} className="tm-tabular">
      {formatElapsed(Math.floor(Date.now() / 1000) - startUnix)}
    </span>
  );
});

const stepLabelCache = new WeakMap<ComputerSession["steps"][number], string>();
const milestoneLabelCache = new WeakMap<
  NonNullable<NonNullable<ComputerSession["job"]>["milestones"]>[number],
  string
>();
const plainStepsCache = new WeakMap<ComputerSession, string[]>();

export function collectPlainSteps(turn: ComputerSession): string[] {
  const cached = plainStepsCache.get(turn);
  if (cached) return cached;
  const lines: string[] = [];
  const push = (clean: string) => {
    if (clean && lines[lines.length - 1] !== clean) lines.push(clean);
  };
  for (const m of turn.job?.milestones ?? []) {
    let clean = milestoneLabelCache.get(m);
    if (clean === undefined) {
      clean = m.text?.trim() ? withoutSilentWord(m.text.trim()).trim() : "";
      milestoneLabelCache.set(m, clean);
    }
    push(clean);
  }
  for (const st of turn.steps ?? []) {
    let clean = stepLabelCache.get(st);
    if (clean === undefined) {
      clean = withoutSilentWord(humanizeStep(st.tool, st.summary)).trim();
      stepLabelCache.set(st, clean);
    }
    push(clean);
  }
  plainStepsCache.set(turn, lines);
  return lines;
}

function estimateDurationSec(turn: ComputerSession): number | null {
  if (!turn.created_at) return null;
  if (turn.finished_at && turn.finished_at > turn.created_at) return turn.finished_at - turn.created_at;
  const lastStepTs = turn.steps?.[turn.steps.length - 1]?.ts ?? 0;
  const lastMsTs = turn.job?.milestones?.[turn.job.milestones.length - 1]?.ts ?? 0;
  const end = Math.max(lastStepTs, lastMsTs);
  if (end > turn.created_at) return end - turn.created_at;
  return null;
}

/** Isolated thought reader so streamed thoughts never re-render the rest of the transcript. */
function LiveThought({ sessionId, fallback }: { sessionId: string; fallback?: string }) {
  const thought = useSessionStreamThought(sessionId);
  const text = streamedText(thought || fallback || "").trim();
  if (!text) return null;
  return <p className="tm-work-thought">{text}</p>;
}

/** Isolated streaming text leaf so incoming tokens never re-render sibling turns. */
export const StreamingReply = memo(function StreamingReply({
  sessionId,
  fallback,
}: {
  sessionId: string;
  fallback?: string;
}) {
  const streamText = useSessionStreamText(sessionId);
  const text = streamedText(streamText || fallback || "");
  if (!text.trim()) return null;
  return (
    <div className="tm-reply is-streaming" data-testid="live-stream-reply">
      <NextMarkdown text={text} />
    </div>
  );
});

const EMPTY_STEPS: string[] = [];

export const LiveWork = memo(function LiveWork({ turn }: { turn: ComputerSession }) {
  const [open, setOpen] = useState(false);
  const isRunning = turn.status === "running";
  const rawStepCount = turn.steps?.length ?? 0;
  // Collapsed settled turns only display the count; defer humanizing step labels until expanded.
  const needSteps = isRunning || open || rawStepCount === 0;
  const steps = useMemo(() => (needSteps ? collectPlainSteps(turn) : EMPTY_STEPS), [needSteps, turn]);
  const stepCount = rawStepCount || steps.length;
  const thought = streamedText(turn.stream_thought ?? "").trim();
  const hasRealThought = Boolean(thought);

  if (isRunning) {
    const hasHistory = steps.length > 0 || hasRealThought;

    return (
      <div className="tm-work is-live" data-testid="live-work">
        <div className="tm-work-row">
          <Cloud>
            <button
              type="button"
              className="tm-work-toggle"
              aria-expanded={open}
              disabled={!hasHistory}
              onClick={() => setOpen((v) => !v)}
            >
              {hasHistory && <ChevronRight size={14} className={`tm-chev ${open ? "is-open" : ""}`} aria-hidden />}
              <ThoughtLine sessionId={turn.id} fallback={turn.stream_thought} step={steps[steps.length - 1] ?? ""} />
            </button>
            <span className="tm-work-time">
              <ElapsedClock key={turn.created_at} startUnix={turn.created_at} />
            </span>
          </Cloud>
        </div>
        {open && (
          <div className="tm-work-details">
            <LiveThought sessionId={turn.id} fallback={turn.stream_thought} />
            {steps.length > 0 && (
              <ol className="tm-work-steps">
                {steps.map((step, idx) => (
                  <li key={`${idx}-${step}`}>{step}</li>
                ))}
              </ol>
            )}
          </div>
        )}
      </div>
    );
  }

  // Collapsed receipt line once work has settled or paused for input.
  if (stepCount === 0 && !hasRealThought) return null;
  const duration = estimateDurationSec(turn);
  const stepWord = stepCount === 1 ? "1 step" : `${stepCount} steps`;
  const waiting = turn.status === "needs_human" || turn.status === "paused";
  const verb = waiting
    ? "Waiting after"
    : turn.status === "interrupted"
      ? "Interrupted"
      : turn.status === "cancelled" || turn.status === "failed"
        ? "Stopped"
        : "Done";
  const receipt = waiting
    ? stepCount > 0
      ? `${verb} ${stepWord}`
      : "Waiting for you"
    : duration && stepCount > 0
      ? `${verb} in ${formatElapsed(duration)}, ${stepWord}`
      : duration
        ? `${verb} in ${formatElapsed(duration)}`
        : stepCount > 0
          ? `${verb}, ${stepWord}`
          : verb;

  return (
    <div className="tm-receipt" data-testid="work-receipt">
      <button
        type="button"
        className="tm-receipt-toggle"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
      >
        <ChevronRight size={13} className={`tm-chev ${open ? "is-open" : ""}`} aria-hidden />
        <span>{receipt}</span>
      </button>
      {open && (
        <div className="tm-work-details">
          {hasRealThought && <p className="tm-work-thought">{thought}</p>}
          {steps.length > 0 && (
            <ol className="tm-work-steps">
              {steps.map((step, idx) => (
                <li key={`${idx}-${step}`}>{step}</li>
              ))}
            </ol>
          )}
        </div>
      )}
    </div>
  );
});
