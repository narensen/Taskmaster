import { useLayoutEffect, useRef, type CSSProperties, type PointerEvent, type ReactNode } from "react";
import { LIVELY, project, rubber, Speed, Spring } from "../src/next/motion/spring";
import { calm, touch } from "./feel";

/**
 * The screens. The drop under the chosen one is a real thing: it can be held and slid along the dock, ticks in the
 * hand at every screen, stretches with its speed, and lands where a throw would take it.
 */
export function Dock<T extends string>({ tabs, tab, go, children }: { tabs: readonly T[]; tab: T; go: (tab: T) => void; children: (tab: T) => ReactNode }) {
  const nav = useRef<HTMLElement>(null);
  const drop = useRef<HTMLElement>(null);
  const spring = useRef<Spring>(undefined);
  const width = useRef(0);
  const hand = useRef<{ id: number; x: number; from: number; speed: Speed; held: boolean; near: number } | null>(null);
  const at = tabs.indexOf(tab);

  const draw = (x: number, v: number) => {
    const long = Math.min(0.26, Math.abs(v) / 5200);
    if (drop.current) drop.current.style.transform = `translateX(${x}px) scale(${1 + long}, ${1 - long * 0.55})`;
  };
  useLayoutEffect(() => {
    const el = nav.current!;
    const s = (spring.current ??= new Spring(0, draw));
    const place = () => {
      width.current = (el.clientWidth - 10) / tabs.length;
      if (!hand.current?.held) s.hold(tabs.indexOf(tab) * width.current);
    };
    if (!width.current || calm() || document.hidden) place();
    else s.to(at * width.current, LIVELY);
    // Watching says the size once at the start, which must not cut the way short.
    let told = false;
    const size = new ResizeObserver(() => { if (told) place(); told = true; });
    size.observe(el);
    return () => size.disconnect();
  }, [at, tab, tabs]);
  useLayoutEffect(() => () => spring.current?.stop(), []);

  const light = (near: number) => nav.current?.querySelectorAll("button").forEach((b, i) => b.toggleAttribute("data-near", i === near));
  const down = (e: PointerEvent) => {
    if (e.button || hand.current) return;
    const speed = new Speed();
    speed.add(e.clientX, e.timeStamp);
    hand.current = { id: e.pointerId, x: e.clientX, from: 0, speed, held: false, near: at };
  };
  const move = (e: PointerEvent) => {
    const h = hand.current;
    const s = spring.current;
    if (!h || !s || h.id !== e.pointerId) return;
    h.speed.add(e.clientX, e.timeStamp);
    if (!h.held) {
      if (Math.abs(e.clientX - h.x) < 9) return;
      h.held = true;
      h.x = e.clientX;
      h.from = s.value;
      nav.current!.setPointerCapture(e.pointerId);
      nav.current!.dataset.held = "";
    }
    const end = (tabs.length - 1) * width.current;
    const raw = h.from + e.clientX - h.x;
    const x = raw < 0 ? rubber(raw, 90) : raw > end ? end + rubber(raw - end, 90) : raw;
    s.hold(x, h.speed.now(e.timeStamp));
    const near = Math.max(0, Math.min(tabs.length - 1, Math.round(x / width.current)));
    if (near === h.near) return;
    h.near = near;
    light(near);
    touch("tick");
  };
  const up = (e: PointerEvent) => {
    const h = hand.current;
    const s = spring.current;
    if (!h || h.id !== e.pointerId) return;
    hand.current = null;
    if (!h.held || !s) return;
    delete nav.current!.dataset.held;
    light(-1);
    const v = e.type === "pointercancel" ? 0 : h.speed.now(e.timeStamp);
    const to = Math.max(0, Math.min(tabs.length - 1, Math.round((s.value + project(v, 0.99)) / width.current)));
    if (calm()) s.hold(to * width.current);
    else s.to(to * width.current, LIVELY, v);
    if (to !== h.near) touch("tick");
    if (to !== at) go(tabs[to]!);
  };
  return (
    <nav ref={nav} className="cloud-nav" aria-label="Screens" style={{ "--tabs": tabs.length } as CSSProperties} onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={up}>
      <i ref={drop} className="cloud-drop" aria-hidden />
      {tabs.map((t) => (
        <button type="button" key={t} aria-current={t === tab ? "page" : undefined} onClick={() => { if (t !== tab) touch("tick"); go(t); }}>
          {children(t)}
        </button>
      ))}
    </nav>
  );
}
