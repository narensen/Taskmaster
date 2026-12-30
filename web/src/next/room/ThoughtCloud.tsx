import { memo, useEffect, useRef, useState, type ReactNode } from "react";
import { useSessionStreamThought } from "../store/clientStore";
import { streamedText } from "../store/humanize";
import { MUSINGS, thoughtLine } from "../store/thoughtLine";
import "./thought-cloud.css";

/** Long enough to read a line before the next one takes its place. */
const HOLD_MS = 1500;
const MUSE_MS = 4200;

/** A word of the bot's own while there is nothing to report. It goes by the clock, so both clouds say the same. */
export function useMusing(on: boolean): string {
  const [turn, setTurn] = useState(() => Math.floor(Date.now() / MUSE_MS));
  useEffect(() => {
    if (!on) return;
    let timer: number | null = null;
    const schedule = () => {
      if (document.hidden) {
        if (timer !== null) {
          window.clearTimeout(timer);
          timer = null;
        }
        return;
      }
      const now = Date.now();
      setTurn(Math.floor(now / MUSE_MS));
      if (timer !== null) window.clearTimeout(timer);
      timer = window.setTimeout(schedule, MUSE_MS - (now % MUSE_MS) + 5);
    };
    schedule();
    document.addEventListener("visibilitychange", schedule);
    return () => {
      document.removeEventListener("visibilitychange", schedule);
      if (timer !== null) window.clearTimeout(timer);
    };
  }, [on]);
  return MUSINGS[turn % MUSINGS.length]!;
}

/** The newest of what the bot thought and what it did, each held long enough to read. */
function useNewest(thought: string, step: string): string {
  const [line, setLine] = useState(step || thought);
  const next = useRef(line);
  const since = useRef(0);
  const timer = useRef(0);
  const seen = useRef({ thought, step });
  useEffect(() => {
    const was = seen.current;
    seen.current = { thought, step };
    const fresh = step !== was.step ? step : thought !== was.thought ? thought : "";
    if (!fresh || fresh === next.current) return;
    next.current = fresh;
    if (timer.current) return;
    const show = () => {
      timer.current = 0;
      since.current = performance.now();
      setLine(next.current);
    };
    const wait = since.current + HOLD_MS - performance.now();
    if (wait <= 0) show();
    else timer.current = window.setTimeout(show, wait);
  }, [thought, step]);
  useEffect(() => () => {
    window.clearTimeout(timer.current);
    timer.current = 0;
  }, []);
  return line;
}

/** The shape: a soft body with puffs around it and two small ones that lead to who is thinking. */
export function Cloud({ className = "", children }: { className?: string; children: ReactNode }) {
  return (
    <div className={`tm-cloud ${className}`}>
      <span className="tm-cloud-puffs" aria-hidden><i /><i /><i /><i /><i /></span>
      <div className="tm-cloud-body">{children}</div>
      <span className="tm-cloud-tail" aria-hidden><i /><i /></span>
    </div>
  );
}

/** What goes through the bot's head, in one line. Frequency x cardinality: stream flushes x one running turn, over the last 700 characters. */
export const ThoughtLine = memo(function ThoughtLine({ sessionId, fallback, step }: { sessionId: string; fallback?: string; step: string }) {
  const rawThought = useSessionStreamThought(sessionId);
  const line = useNewest(thoughtLine(streamedText(rawThought || fallback || "")), step);
  const musing = useMusing(!line);
  const text = line || `${musing}…`;
  return <span key={text} className="tm-work-current tm-cloud-line" data-testid="thought-line">{text}</span>;
});
