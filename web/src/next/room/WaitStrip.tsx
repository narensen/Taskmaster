import { memo, useEffect, useRef, useState } from "react";
import { ChevronRight, ExternalLink, X } from "lucide-react";
import { store, useStore } from "../store/clientStore";
import { formatCheckedAgo, waitRoomText } from "../store/humanize";
import { go } from "../store/router";
import type { ComputerWait } from "../store/types";
import { waitLink } from "../store/waitsApi";

/** Updates only its own text node every 5 s while mounted so wait timestamps stay fresh without room re-renders. */
const CheckedAgoText = memo(function CheckedAgoText({ unixSec }: { unixSec: number }) {
  const spanRef = useRef<HTMLSpanElement>(null);

  useEffect(() => {
    const el = spanRef.current;
    if (!el || !unixSec) return;
    const paint = () => {
      const next = `checked ${formatCheckedAgo(unixSec)}`;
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
      if (timer === null) timer = window.setInterval(paint, 5_000);
    };
    sync();
    document.addEventListener("visibilitychange", sync);
    return () => {
      document.removeEventListener("visibilitychange", sync);
      if (timer !== null) window.clearInterval(timer);
    };
  }, [unixSec]);

  if (!unixSec) return null;
  return (
    <span ref={spanRef} className="tm-wait-checked tm-tabular">
      {`checked ${formatCheckedAgo(unixSec)}`}
    </span>
  );
});

function WaitOpenAction({ wait }: { wait: ComputerWait }) {
  const link = waitLink(wait);
  if (!link) return null;
  const label = wait.title ? `Open ${wait.title}` : "Open";
  if (link.startsWith("/")) {
    return (
      <button
        type="button"
        className="tm-btn-text tm-wait-action"
        aria-label={label}
        onClick={() => go(link)}
      >
        <ExternalLink size={12} strokeWidth={1.7} aria-hidden />
        <span>Open</span>
      </button>
    );
  }
  const external = /^https?:\/\//i.test(link);
  return (
    <a
      className="tm-btn-text tm-wait-action"
      href={link}
      aria-label={label}
      target={external ? "_blank" : undefined}
      rel={external ? "noreferrer" : undefined}
    >
      <ExternalLink size={12} strokeWidth={1.7} aria-hidden />
      <span>Open</span>
    </a>
  );
}

const WaitLine = memo(function WaitLine({ wait }: { wait: ComputerWait }) {
  const busy = useStore((s) => Boolean(s.busyAction[`wait:${wait.id}`]));
  const isUnreachable = wait.status === "unreachable";
  const lineText = waitRoomText(wait);
  const showChecked = !isUnreachable && Boolean(wait.last_checked_at);

  return (
    <div
      className={`tm-wait-row ${isUnreachable ? "is-unreachable" : ""}`}
      data-testid={`room-wait-${wait.id}`}
    >
      <span className="tm-wait-copy">
        <span className="tm-wait-text">{lineText}</span>
        {showChecked && wait.last_checked_at ? (
          <>
            <span className="tm-wait-sep" aria-hidden> · </span>
            <CheckedAgoText unixSec={wait.last_checked_at} />
          </>
        ) : null}
      </span>
      <span className="tm-wait-actions">
        <WaitOpenAction wait={wait} />
        <button
          type="button"
          className="tm-btn-text tm-wait-action"
          disabled={busy}
          aria-label={`Stop watching ${wait.title || "this item"}`}
          onClick={() => void store.cancelWait(wait.id)}
        >
          <X size={12} strokeWidth={1.8} aria-hidden />
          <span>{busy ? "Stopping…" : "Stop"}</span>
        </button>
      </span>
    </div>
  );
});

export const WaitStrip = memo(function WaitStrip({ waits }: { waits: ComputerWait[] }) {
  const [expanded, setExpanded] = useState(false);

  useEffect(() => {
    if (waits.length <= 1) setExpanded(false);
  }, [waits.length]);

  if (waits.length === 0) return null;

  if (waits.length === 1) {
    return (
      <div className="tm-wait-strip" role="region" aria-label="Watching" data-testid="room-wait-strip">
        <div className="tm-room-column">
          <WaitLine wait={waits[0]!} />
        </div>
      </div>
    );
  }

  const unreachableCount = waits.filter((w) => w.status === "unreachable").length;
  const summary =
    unreachableCount > 0
      ? `Watching ${waits.length} items · ${unreachableCount} unreachable`
      : `Watching ${waits.length} items`;

  return (
    <div className="tm-wait-strip" role="region" aria-label="Watching" data-testid="room-wait-strip">
      <div className="tm-room-column">
        <button
          type="button"
          className="tm-wait-summary"
          aria-expanded={expanded}
          onClick={() => setExpanded((v) => !v)}
          data-testid="room-wait-toggle"
        >
          <ChevronRight size={13} className={`tm-chev ${expanded ? "is-open" : ""}`} aria-hidden />
          <span>{summary}</span>
        </button>
        {expanded && (
          <div className="tm-wait-list" data-testid="room-wait-list">
            {waits.map((w) => (
              <WaitLine key={w.id} wait={w} />
            ))}
          </div>
        )}
      </div>
    </div>
  );
});
