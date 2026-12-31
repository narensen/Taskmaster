import { memo, useRef, type PointerEvent } from "react";
import { X } from "lucide-react";
import { still, useShuffle } from "../motion/move";
import { LIVELY, project, QUICK, rubber, Speed, Spring } from "../motion/spring";
import { store, useStore } from "../store/clientStore";
import type { StoreNotice as Notice } from "../store/types";

/** A short word in the corner. It can be thrown out of the window to the right, and caught again on the way. */
const Toast = memo(function Toast({ notice }: { notice: Notice }) {
  const box = useRef<HTMLDivElement>(null);
  const hand = useRef<{ from: number; speed: Speed; spring: Spring; moved: boolean } | null>(null);
  const draw = (x: number) => {
    const el = box.current;
    if (!el) return;
    el.style.transform = x ? `translateX(${x}px)` : "";
    el.style.opacity = x > 0 ? String(Math.max(0, 1 - x / 420)) : "";
  };
  const down = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button || (e.target as HTMLElement).closest("button")) return;
    const spring = hand.current?.spring ?? new Spring(0, draw);
    spring.stop();
    box.current!.setPointerCapture(e.pointerId);
    hand.current = { from: e.clientX - spring.value, speed: new Speed(), spring, moved: false };
    hand.current.speed.add(e.clientX, e.timeStamp);
  };
  const move = (e: PointerEvent) => {
    const h = hand.current;
    if (!h || !box.current?.hasPointerCapture(e.pointerId)) return;
    const x = e.clientX - h.from;
    h.speed.add(e.clientX, e.timeStamp);
    h.moved ||= Math.abs(x) > 3;
    if (h.moved) h.spring.hold(x < 0 ? rubber(x, 200) : x);
  };
  const up = (e: PointerEvent) => {
    const h = hand.current;
    if (!h?.moved) return;
    h.moved = false;
    const v = h.speed.now(e.timeStamp);
    if (h.spring.value + project(v, 0.99) < 140) return h.spring.to(0, LIVELY, v);
    const gone = () => store.dismissNotice(notice.id);
    box.current!.dataset.thrown = "";
    if (still()) gone();
    else h.spring.to(460, QUICK, Math.max(v, 600), gone);
  };
  return (
    <div ref={box} className={`tm-toast ${notice.tone === "error" ? "is-error" : ""}`} onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={up}>
      <span>{notice.text}</span>
      {notice.act && <button type="button" className="tm-btn-text" onClick={() => { store.dismissNotice(notice.id); notice.act!.run(); }}>{notice.act.label}</button>}
      <button type="button" className="tm-icon-btn" aria-label="Dismiss notice" onClick={() => store.dismissNotice(notice.id)}>
        <X size={13} aria-hidden />
      </button>
    </div>
  );
});

export const Notices = memo(function Notices() {
  const notices = useStore((s) => s.notices);
  const box = useRef<HTMLDivElement>(null);
  useShuffle(box, notices.map((n) => n.id).join(), { foot: true, from: [56, 0], out: { transform: "translateX(90px) scale(0.96)", opacity: 0 }, feel: LIVELY });
  return <div ref={box} className="tm-notices" role="status" aria-live="polite">{notices.map((n) => <Toast key={n.id} notice={n} />)}</div>;
});
