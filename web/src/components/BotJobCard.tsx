import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { Activity, ChevronDown, CornerDownRight, Hand, Play, Square, ArrowLeftRight } from "lucide-react";
import type { ComputerSession } from "../api";
import { jobStatusLine, latestMilestone } from "../botJob";

/**
 * One collapsed card for a bot job that is running in the background. It shows a plain-text
 * status line, the latest checkpoint and a small live screen, with Steer and Stop (plus Resume
 * and Switch provider when paused on a provider quota limit). Questions go through the chat
 * composer; the card never interrupts the worker on its own.
 */
export function BotJobCard({
  turn,
  onSteer,
  onInspect,
  onProgress,
  onAnswer,
  checking,
  onStop,
  onResume,
  onSwitchProvider,
  voiceStateLine,
}: {
  turn: ComputerSession;
  onProgress?: () => void;
  onAnswer?: () => void;
  checking?: boolean;
  onInspect?: (screen: NonNullable<ComputerSession["latest_screen"]>) => void;
  onSteer: (text: string) => Promise<boolean>;
  onStop: () => Promise<void>;
  onResume?: () => Promise<void>;
  onSwitchProvider?: () => void;
  voiceStateLine?: string | null;
}) {
  const [now, setNow] = useState(() => Math.floor(Date.now() / 1000));
  const [open, setOpen] = useState(false);
  const [inlinePreview, setScreenOpen] = useState(false);
  const screenOpen = inlinePreview && !onInspect;
  const [steering, setSteering] = useState(false);
  const [steerText, setSteerText] = useState("");
  const [busy, setBusy] = useState(false);
  const [stopping, setStopping] = useState(false);
  const detailsId = useId();
  const steerButtonRef = useRef<HTMLButtonElement>(null);
  const wasSteering = useRef(false);

  useEffect(() => {
    if (turn.status !== "running") return;
    const t = window.setInterval(() => setNow(Math.floor(Date.now() / 1000)), 1000);
    return () => window.clearInterval(t);
  }, [turn.status]);

  useEffect(() => {
    if (wasSteering.current && !steering) steerButtonRef.current?.focus();
    wasSteering.current = steering;
  }, [steering]);

  const waiting = turn.status === "needs_human";
  const paused = turn.status === "paused";
  const milestones = turn.job?.milestones ?? [];
  const queued = turn.job?.steers?.findLast(s => s.state === "queued");
  const screen = turn.latest_screen;
  const screenSrc = screen ? `data:${screen.mime};base64,${screen.data}` : null;

  const submitSteer = async (e: FormEvent) => {
    e.preventDefault();
    const text = steerText.trim();
    if (!text || busy) return;
    setBusy(true);
    try {
      const ok = await onSteer(text);
      if (ok) {
        setSteerText("");
        setSteering(false);
      }
    } catch {
      // The parent reports the failure; keep the instruction so it can be retried.
    } finally {
      setBusy(false);
    }
  };

  const stop = async () => {
    if (stopping) return;
    setStopping(true);
    try {
      await onStop();
    } catch {
      // The parent reports the failure and keeps the job visible.
    } finally {
      setStopping(false);
    }
  };

  const resume = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await onResume?.();
    } catch {
      // The parent reports the failure so the card can be retried.
    } finally {
      setBusy(false);
    }
  };

  return (
    <section
      className={`job-card ${paused ? "is-paused" : waiting ? "is-waiting" : "is-working"} ${open ? "is-open" : ""}`}
      data-testid="bot-job-card"
      aria-label="Background job"
      aria-busy={busy || stopping || undefined}
    >
      <div className="job-card-main">
        <button
          type="button"
          className="job-card-toggle"
          onClick={() => setOpen((v) => !v)}
          aria-expanded={open}
          aria-controls={detailsId}
          data-testid="bot-job-toggle"
        >
          <span className={`job-card-glyph ${waiting || paused ? "" : "is-live"}`} aria-hidden />
          <span className="job-card-lines">
            <span className="job-status-line" data-testid="bot-job-status">
              {jobStatusLine(turn, now)}
            </span>
            <span className="job-milestone clip" data-testid="bot-job-milestone">
              {waiting ? "Your input is needed" : paused ? "Run paused" : latestMilestone(turn)}
            </span>
            {voiceStateLine && (
              <span className="job-voice-line clip" data-testid="bot-job-voice-state">
                {voiceStateLine}
              </span>
            )}
          </span>
          <ChevronDown size={14} className="job-card-chev" aria-hidden />
        </button>
        {screenSrc && (
          <button
            type="button"
            className="job-thumb"
            onClick={() => onInspect && screen ? onInspect(screen) : setScreenOpen((v) => !v)}
            title={screenOpen ? "Hide screen" : "Show screen"}
            aria-label={screenOpen ? "Hide screen" : "Show screen"}
            aria-pressed={!onInspect ? screenOpen : undefined}
            data-testid="bot-job-thumb"
          >
            <img src={screenSrc} alt="Latest screen capture" />
          </button>
        )}
      </div>

      {screenOpen && screenSrc && (
        <div className="job-screen">
          <img src={screenSrc} alt="Enlarged screen capture" />
          {screen?.info && <div className="job-screen-cap small mono">{screen.info}</div>}
        </div>
      )}

      {open && (
        <div className="job-details-body" id={detailsId}>
          <div className="job-goal"><strong>Goal</strong><p>{turn.task || "No goal recorded"}</p></div>
          {turn.stream_thought?.trim() && (
            <div className="comp-thought-body small" data-testid="bot-job-thought">
              {turn.stream_thought.trim()}
            </div>
          )}
          <ol className="job-milestones" data-testid="bot-job-milestones">
            {milestones.length === 0 && turn.steps.length === 0 && !turn.stream_thought?.trim() && (
              <li className="muted">Waiting for first step…</li>
            )}
            {milestones.map((m) => (
              <li key={m.seq} className={`job-ms job-ms-${m.kind}`}>
                <span className="job-ms-time mono">
                  {new Date(m.ts * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}
                </span>
                <span>{m.text}</span>
              </li>
            ))}
            {milestones.length === 0 &&
              turn.steps.slice(-8).map((st, idx) => (
                <li key={`step-${idx}`} className="job-ms job-ms-progress">
                  <span className="job-ms-time mono">#{st.seq}</span>
                  <span>{st.summary || st.tool}</span>
                </li>
              ))}
          </ol>
          {milestones.length === 0 && turn.steps.length > 8 && (
            <div className="job-more muted small">Showing the latest 8 of {turn.steps.length} steps</div>
          )}
        </div>
      )}

      {queued && (
        <div className="job-queued small" data-testid="bot-job-queued">
          Steer goes in with the next step: {queued.text}
        </div>
      )}

      <div className="job-card-actions">
        {onProgress && !steering && (
          <button type="button" className="job-action job-progress-btn" onClick={onProgress} disabled={checking}>
            <Activity size={15} aria-hidden /> {checking ? "Checking…" : "Check progress"}
          </button>
        )}
        {onAnswer && waiting && !steering && (
          <button type="button" className="job-action" onClick={onAnswer}>
            <Hand size={13} aria-hidden /> Answer below
          </button>
        )}
        {paused ? (
          <>
            {onResume && (
              <button
                type="button"
                className="job-action"
                disabled={busy}
                onClick={() => void resume()}
                data-testid="bot-job-resume"
              >
                <Play size={12} aria-hidden /> Resume
              </button>
            )}
            {onSwitchProvider && (
              <button
                type="button"
                className="job-action"
                onClick={onSwitchProvider}
                data-testid="bot-job-switch"
              >
                <ArrowLeftRight size={12} aria-hidden /> Switch provider
              </button>
            )}
          </>
        ) : steering ? (
          <form className="job-steer-form" onSubmit={(e) => void submitSteer(e)}>
            <input
              autoFocus
              value={steerText}
              onChange={(e) => setSteerText(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  e.preventDefault();
                  e.stopPropagation();
                  setSteering(false);
                }
              }}
              placeholder="What should it change?"
              aria-label="Steer instruction"
              disabled={busy}
              data-testid="bot-job-steer-input"
            />
            <button type="submit" className="job-action" disabled={busy || !steerText.trim()}>
              {busy ? "Sending…" : "Send"}
            </button>
          </form>
        ) : (
          <button
            type="button"
            ref={steerButtonRef}
            className="job-action"
            onClick={() => setSteering(true)}
            disabled={stopping}
            data-testid="bot-job-steer"
          >
            <CornerDownRight size={13} aria-hidden /> Steer
          </button>
        )}
        <button
          type="button"
          className="job-action"
          onClick={() => void stop()}
          disabled={stopping}
          data-testid="bot-job-stop"
        >
          <Square size={11} aria-hidden /> {stopping ? "Stopping…" : "Stop"}
        </button>
      </div>
    </section>
  );
}
