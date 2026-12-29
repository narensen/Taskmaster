import { useLayoutEffect, useRef, type PointerEvent } from "react";
import { leave } from "../src/next/motion/move";
import { LIVELY, project, QUICK, rubber, Speed, Spring } from "../src/next/motion/spring";
import { calm } from "./feel";

/** A short word at the top. A tap opens what it is about, and a flick sends it back up. */
export function Toast({ text, bad, tap, gone }: { text: string; bad: boolean; tap: () => void; gone: () => void }) {
  const box = useRef<HTMLButtonElement>(null);
  const hand = useRef<{ y: number; speed: Speed; moved: boolean } | null>(null);
  const spring = useRef<Spring>(undefined);
  spring.current ??= new Spring(0, (y) => { if (box.current) box.current.style.transform = y ? `translateY(${y}px)` : ""; });
  const thrown = useRef(false);
  useLayoutEffect(() => {
    const el = box.current!;
    const s = spring.current!;
    if (!calm() && !document.hidden) {
      s.hold(-90);
      s.to(0, LIVELY);
    }
    return () => {
      s.stop();
      if (!thrown.current && !calm()) leave(el, el.getBoundingClientRect(), [{ transform: "none", opacity: 1 }, { transform: "translateY(-70px) scale(0.94)", opacity: 0 }]);
    };
  }, []);
  const down = (e: PointerEvent) => {
    spring.current!.stop();
    hand.current = { y: e.clientY - spring.current!.value, speed: new Speed(), moved: false };
    hand.current.speed.add(e.clientY, e.timeStamp);
    box.current!.setPointerCapture(e.pointerId);
  };
  const move = (e: PointerEvent) => {
    const h = hand.current;
    if (!h) return;
    h.speed.add(e.clientY, e.timeStamp);
    const y = e.clientY - h.y;
    h.moved ||= Math.abs(y) > 7;
    if (h.moved) spring.current!.hold(y > 0 ? rubber(y, 120) : y);
  };
  const up = (e: PointerEvent) => {
    const h = hand.current;
    hand.current = null;
    if (!h) return;
    const v = h.speed.now(e.timeStamp);
    if (!h.moved || spring.current!.value + project(v, 0.99) > -34) return spring.current!.to(0, LIVELY, h.moved ? v : 0);
    thrown.current = true;
    if (calm()) gone();
    else spring.current!.to(-150, QUICK, Math.min(v, -300), gone);
  };
  const click = () => { if (Math.abs(spring.current!.value) < 6 && !thrown.current) tap(); };
  return <button ref={box} type="button" className="cloud-toast" role="status" data-tone={bad ? "error" : undefined} onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={up} onClick={click}>{text}</button>;
}
