import { useState } from "react";
import type { DayMark } from "../store/types";

export function DayLine({
  past,
  future,
  onSelectPast,
  onSelectFuture,
}: {
  past: DayMark[];
  future: DayMark[];
  onSelectPast: (sessionId: string) => void;
  onSelectFuture: (routineId: string) => void;
}) {
  const [active, setActive] = useState<DayMark | null>(null);

  if (past.length === 0 && future.length === 0) return null;

  const choose = (mark: DayMark) => {
    setActive(mark);
    if (mark.side === "past" && mark.sessionId) onSelectPast(mark.sessionId);
    else if (mark.side === "future" && mark.routineId) onSelectFuture(mark.routineId);
  };

  return (
    <div
      className="tm-dayline"
      aria-label="Today’s work and upcoming promises"
      data-testid="day-line"
      onMouseLeave={() => setActive(null)}
    >
      <div className="tm-dayline-track">
        <div className="tm-dayline-half is-past" role="group" aria-label="Finished today">
          {past.map((mark) => (
            <button
              key={mark.id}
              type="button"
              className={`tm-day-mark is-${mark.status} ${active?.id === mark.id ? "is-active" : ""}`}
              aria-label={`${mark.title}, ${mark.detail}`}
              onMouseEnter={() => setActive(mark)}
              onFocus={() => setActive(mark)}
              onBlur={() => setActive((cur) => (cur?.id === mark.id ? null : cur))}
              onClick={() => choose(mark)}
            >
              <span className="tm-day-dot" aria-hidden />
              <span className="tm-day-time tm-tabular">{mark.timeLabel}</span>
            </button>
          ))}
        </div>

        <span className="tm-day-now" aria-hidden>
          <span className="tm-day-now-tick" />
          <span className="tm-day-now-label">Now</span>
        </span>

        <div className="tm-dayline-half is-future" role="group" aria-label="Upcoming promises">
          {future.map((mark) => (
            <button
              key={mark.id}
              type="button"
              className={`tm-day-mark is-scheduled ${active?.id === mark.id ? "is-active" : ""}`}
              aria-label={`${mark.title}, ${mark.detail}`}
              onMouseEnter={() => setActive(mark)}
              onFocus={() => setActive(mark)}
              onBlur={() => setActive((cur) => (cur?.id === mark.id ? null : cur))}
              onClick={() => choose(mark)}
            >
              <span className="tm-day-dot" aria-hidden />
              <span className="tm-day-time tm-tabular">{mark.timeLabel}</span>
            </button>
          ))}
        </div>
      </div>

      {active && (
        <div className="tm-dayline-readout" role="status">
          <span className="tm-dayline-readout-title">{active.title}</span>
          <span className="tm-dayline-readout-meta">{active.detail}</span>
        </div>
      )}
    </div>
  );
}
