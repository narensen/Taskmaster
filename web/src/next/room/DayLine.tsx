import { memo, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import type { Bot } from "../../api";
import type { BotMoodState, DayMark } from "../store/types";
import { BotMark } from "../ui/BotMark";
import { subscribeWorld, worldRuns } from "../world/support";

const DAY_MS = 86_400_000;
/** Label room as a share of the line, worked out for the narrowest phone. */
const CHAR_SHARE = 1.8;
const LABEL_GAP = 2;

function startOfDay(ms: number): number {
  const d = new Date(ms);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

/** Position on the line in percent, midnight to midnight. Later days sit at the far end. */
function place(ms: number, dayStart: number): number {
  return Math.min(98, Math.max(2, ((ms - dayStart) / DAY_MS) * 100));
}

/** A clock time for today, a day name for anything later. */
function labelFor(mark: DayMark, dayStart: number): string {
  const days = Math.floor((mark.atMs - dayStart) / DAY_MS);
  if (days < 1) return mark.timeLabel;
  return days === 1 ? "Tomorrow" : new Date(mark.atMs).toLocaleDateString(undefined, { weekday: "short" });
}

/**
 * The bot's day as a line from midnight to midnight. The bot stands at the current time,
 * with finished work behind it and promised work ahead.
 */
export const DayLine = memo(function DayLine({
  bot,
  state,
  past,
  future,
  onSelectPast,
  onSelectFuture,
}: {
  bot: Bot | null;
  state: BotMoodState;
  past: DayMark[];
  future: DayMark[];
  onSelectPast: (sessionId: string) => void;
  onSelectFuture: (routineId: string) => void;
}) {
  const worldLive = useSyncExternalStore(subscribeWorld, worldRuns);
  const [active, setActive] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());

  // One tick a minute for one mounted line while visible. The marks are at most 20.
  useEffect(() => {
    let timer: number | null = null;
    const sync = () => {
      if (document.hidden) {
        if (timer !== null) {
          window.clearInterval(timer);
          timer = null;
        }
        return;
      }
      setNow(Date.now());
      if (timer === null) timer = window.setInterval(() => setNow(Date.now()), 60_000);
    };
    sync();
    document.addEventListener("visibilitychange", sync);
    return () => {
      document.removeEventListener("visibilitychange", sync);
      if (timer !== null) window.clearInterval(timer);
    };
  }, []);

  const dayStart = startOfDay(now);
  const nowAt = place(now, dayStart);

  const marks = useMemo(() => {
    let taken = -LABEL_GAP;
    return [...past, ...future].map((mark) => {
      const at = place(mark.atMs, dayStart);
      const label = labelFor(mark, dayStart);
      const width = label.length * CHAR_SHARE;
      const from = at > 88 ? at - width : at < 8 ? at : at - width / 2;
      const fits = from - taken >= LABEL_GAP;
      if (fits) taken = from + width;
      return { mark, at, label: fits ? label : null };
    });
  }, [past, future, dayStart]);

  const choose = (mark: DayMark) => {
    if (mark.side === "past" && mark.sessionId) onSelectPast(mark.sessionId);
    else if (mark.side === "future" && mark.routineId) onSelectFuture(mark.routineId);
  };

  const shown = marks.find(({ mark }) => mark.id === active);

  return (
    <div className="tm-dayline" role="group" aria-label="Today’s work and upcoming promises" data-testid="day-line">
      <div
        className="tm-dayline-track"
        onMouseLeave={() => setActive(null)}
        onKeyDown={(e) => {
          if (e.key === "Escape" && active !== null) {
            e.stopPropagation();
            setActive(null);
          }
        }}
      >
        <span className="tm-dayline-lived" style={{ width: `${nowAt}%` }} aria-hidden />
        {marks.map(({ mark, at, label }) => (
          <button
            key={mark.id}
            type="button"
            className={`tm-day-mark is-${mark.status}${at > 88 ? " is-end" : at < 8 ? " is-start" : ""}`}
            style={{ left: `${at}%` }}
            aria-label={`${mark.title}, ${mark.detail}`}
            onMouseEnter={() => setActive(mark.id)}
            onFocus={() => setActive(mark.id)}
            onBlur={() => setActive(null)}
            onClick={() => choose(mark)}
          >
            <span className="tm-day-dot" aria-hidden />
            {label && !shown && <span className="tm-day-time tm-tabular">{label}</span>}
          </button>
        ))}
        <span className="tm-day-now" style={{ left: `${nowAt}%` }} aria-hidden data-testid="day-now">
          {!worldLive && <BotMark bot={bot} state={state} size={40} />}
        </span>
        {shown && (
          <p
            className={`tm-dayline-readout ${shown.at > 50 ? "is-right" : ""}`}
            style={shown.at > 50 ? { right: `${100 - shown.at}%` } : { left: `${shown.at}%` }}
          >
            <span className="tm-dayline-readout-title">{shown.mark.title}</span>
            <span>{shown.mark.detail}</span>
          </p>
        )}
      </div>
    </div>
  );
});
