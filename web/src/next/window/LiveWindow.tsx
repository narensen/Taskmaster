import { useMemo, useState, type FormEvent, type MouseEvent } from "react";
import { CornerDownLeft, Hand, X } from "lucide-react";
import type { ComputerSession } from "../../api";
import { store, useStore } from "../store/clientStore";
import { collectPlainSteps } from "../room/LiveWork";
import type { ScreenFrame } from "../store/types";
import "./window.css";

export function LiveWindow({
  botId,
  session,
  frame,
  onClose,
}: {
  botId: string;
  session: ComputerSession;
  frame: ScreenFrame;
  onClose: () => void;
}) {
  const takingOver = useStore((s) => s.takingOver);
  const [typeText, setTypeText] = useState("");
  const [clickMark, setClickMark] = useState<{ x: number; y: number } | null>(null);

  // Newest first, at most eight lines, rebuilt only when the session itself changes.
  const steps = useMemo(() => collectPlainSteps(session).slice(-8).reverse(), [session]);

  const onImageClick = (e: MouseEvent<HTMLImageElement>) => {
    if (!takingOver) return;
    const rect = e.currentTarget.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    const px = ((e.clientX - rect.left) / rect.width) * 100;
    const py = ((e.clientY - rect.top) / rect.height) * 100;
    setClickMark({ x: px, y: py });
    window.setTimeout(() => setClickMark(null), 500);
    const nx = Math.max(0, Math.min(999, Math.round((px / 100) * 1000)));
    const ny = Math.max(0, Math.min(999, Math.round((py / 100) * 1000)));
    void store.sendScreenAction({
      action: "click",
      coord_space: "normalized",
      x: nx,
      y: ny,
      wait_after: 0.3,
      capture_after: true,
    });
  };

  const onTypeSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!typeText) return;
    const payload = typeText;
    setTypeText("");
    void store.sendScreenAction({ action: "type", text: payload, wait_after: 0.25, capture_after: true });
  };

  const handleToggleControl = () => {
    if (takingOver) {
      void store.handBack(session);
    } else {
      store.startTakeOver();
    }
  };

  return (
    <aside
      className={`tm-window ${takingOver ? "is-takeover" : ""}`}
      aria-label="Live browser and screen view"
      data-testid="live-window"
    >
      <header className="tm-window-head">
        <div className="tm-window-meta">
          <span className="tm-window-title">{takingOver ? "You are in control" : "Live view"}</span>
          {frame.info && <span className="tm-window-sub">{frame.info}</span>}
        </div>
        <div className="tm-window-actions">
          <button
            type="button"
            className={takingOver ? "tm-btn-accent" : "tm-btn-subtle"}
            onClick={handleToggleControl}
            data-testid="window-takeover-btn"
          >
            <Hand size={14} strokeWidth={1.7} aria-hidden />
            <span>{takingOver ? "Hand back" : "Take over"}</span>
          </button>
          <button
            type="button"
            className="tm-icon-btn"
            aria-label="Close live view"
            onClick={() => {
              store.closeWindow(botId, session.id);
              onClose();
            }}
            data-testid="window-close-btn"
          >
            <X size={16} strokeWidth={1.7} aria-hidden />
          </button>
        </div>
      </header>

      <div className="tm-window-stage">
        <div className="tm-window-frame">
          <img
            src={`data:${frame.mime};base64,${frame.data}`}
            alt={frame.info ? `Live screen: ${frame.info}` : "Live bot screen"}
            className={takingOver ? "is-interactive" : undefined}
            onClick={onImageClick}
          />
          {clickMark && (
            <span
              className="tm-window-ripple"
              style={{ left: `${clickMark.x}%`, top: `${clickMark.y}%` }}
              aria-hidden
            />
          )}
        </div>
        <p className="tm-window-caption">
          {takingOver
            ? "Click anywhere on the view or type below. Choose Hand back when you’re done."
            : "Watching the bot work. Choose Take over to click or type directly."}
        </p>
        {!takingOver && steps.length > 1 && (
          <ol className="tm-window-steps" aria-label="Latest steps, newest first">
            {steps.map((step, idx) => (
              <li key={`${steps.length - idx}-${step}`}>{step}</li>
            ))}
          </ol>
        )}
      </div>

      {takingOver && (
        <form className="tm-window-typebar" onSubmit={onTypeSubmit}>
          <input
            className="tm-input"
            value={typeText}
            onChange={(e) => setTypeText(e.target.value)}
            placeholder="Type into the live screen…"
            aria-label="Type into the live screen"
          />
          <button type="submit" className="tm-btn-subtle" disabled={!typeText}>
            Type
          </button>
          <button
            type="button"
            className="tm-icon-btn"
            aria-label="Press Enter on screen"
            title="Press Enter"
            onClick={() => void store.sendScreenAction({ action: "key", key: "Return", capture_after: true })}
          >
            <CornerDownLeft size={15} strokeWidth={1.7} aria-hidden />
          </button>
        </form>
      )}
    </aside>
  );
}
