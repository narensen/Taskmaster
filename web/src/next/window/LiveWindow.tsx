import { memo, useEffect, useMemo, useRef, useState, type FormEvent, type MouseEvent } from "react";
import { CornerDownLeft, Hand, X } from "lucide-react";
import type { ComputerSession } from "../../api";
import { store, useStore } from "../store/clientStore";
import { collectPlainSteps } from "../room/LiveWork";
import type { ScreenFrame } from "../store/types";
import { FramePresenter, LiveScreenClient } from "./screenStream";
import "./window.css";

export const LiveWindow = memo(function LiveWindow({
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
  const takingOverRef = useRef(takingOver);
  takingOverRef.current = takingOver;

  const [typeText, setTypeText] = useState("");
  const [clickMark, setClickMark] = useState<{ x: number; y: number } | null>(null);
  const [reconnecting, setReconnecting] = useState(false);

  const imgRef = useRef<HTMLImageElement>(null);
  const clientRef = useRef<LiveScreenClient | null>(null);
  const presenterRef = useRef<FramePresenter | null>(null);
  const clickMarkTimerRef = useRef<number | null>(null);
  const initialFrameRef = useRef(frame);
  initialFrameRef.current = frame;

  useEffect(() => {
    return () => {
      if (clickMarkTimerRef.current !== null) {
        window.clearTimeout(clickMarkTimerRef.current);
        clickMarkTimerRef.current = null;
      }
    };
  }, []);

  // Stream frames directly onto the <img> via Blob + Object URL + Image.decode() off the hot path.
  // Zero store writes and zero RoomView/LiveWindow re-renders per frame.
  useEffect(() => {
    const presenter = new FramePresenter({
      onSwap: (url) => {
        if (imgRef.current) imgRef.current.src = url;
      },
    });
    presenterRef.current = presenter;

    // Seed immediately from the initial frame so there is no blank flash before the stream's first chunk.
    const seed = initialFrameRef.current;
    if (seed?.data) {
      presenter.present({ mime: seed.mime, data: seed.data, info: seed.info, hash: seed.hash });
    }

    const client = new LiveScreenClient({
      sessionId: session.id,
      getWatch: () => !takingOverRef.current,
      onFrame: (next) => presenter.present(next),
      onReconnectingChange: setReconnecting,
    });
    clientRef.current = client;
    client.start();

    return () => {
      client.stop();
      if (clientRef.current === client) clientRef.current = null;
      presenter.dispose();
      if (presenterRef.current === presenter) presenterRef.current = null;
    };
  }, [session.id]);

  // Newest first, at most eight lines, rebuilt only when steps or milestones references change.
  const sessionSteps = session.steps;
  const sessionMilestones = session.job?.milestones;
  const steps = useMemo(
    () =>
      collectPlainSteps({
        steps: sessionSteps,
        job: sessionMilestones ? { milestones: sessionMilestones } : undefined,
      } as ComputerSession)
        .slice(-8)
        .reverse(),
    [sessionSteps, sessionMilestones],
  );

  const runAction = (body: Record<string, unknown>) => {
    const actionToken = clientRef.current?.beginAction();
    void store.sendScreenAction({ ...body, session_id: session.id }).then((next) => {
      if (next?.data) {
        clientRef.current?.pushImmediateFrame(
          {
            mime: next.mime,
            data: next.data,
            info: next.info,
            hash: next.hash,
          },
          actionToken,
        );
      }
    });
  };

  const onImageClick = (e: MouseEvent<HTMLImageElement>) => {
    if (!takingOver) return;
    const rect = e.currentTarget.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    const px = ((e.clientX - rect.left) / rect.width) * 100;
    const py = ((e.clientY - rect.top) / rect.height) * 100;
    setClickMark({ x: px, y: py });
    if (clickMarkTimerRef.current !== null) window.clearTimeout(clickMarkTimerRef.current);
    clickMarkTimerRef.current = window.setTimeout(() => {
      clickMarkTimerRef.current = null;
      setClickMark(null);
    }, 500);
    const nx = Math.max(0, Math.min(999, Math.round((px / 100) * 1000)));
    const ny = Math.max(0, Math.min(999, Math.round((py / 100) * 1000)));
    runAction({
      action: "click",
      coord_space: "normalized",
      x: nx,
      y: ny,
      wait_after: 0.05,
      capture_after: true,
    });
  };

  const onTypeSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!typeText) return;
    const payload = typeText;
    setTypeText("");
    runAction({ action: "type", text: payload, wait_after: 0.05, capture_after: true });
  };

  const handleToggleControl = () => {
    if (takingOver) {
      void store.handBack(session);
    } else {
      store.startTakeOver(session.id);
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
          <span className="tm-window-title">
            {takingOver ? "You are in control" : "Live view"}
            {reconnecting && (
              <span
                className="tm-window-reconnecting"
                role="status"
                aria-live="polite"
                data-testid="live-window-reconnecting"
              >
                {" "}· Reconnecting…
              </span>
            )}
          </span>
          {steps[0] && <span className="tm-window-sub">{steps[0]}</span>}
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
            ref={imgRef}
            alt="The bot’s screen"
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
        {takingOver && (
          <p className="tm-window-caption">Click anywhere on the view or type below. Choose Hand back when you’re done.</p>
        )}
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
            data-tip="Press Enter"
            onClick={() => runAction({ action: "key", key: "Return", wait_after: 0.05, capture_after: true })}
          >
            <CornerDownLeft size={15} strokeWidth={1.7} aria-hidden />
          </button>
        </form>
      )}
    </aside>
  );
});
