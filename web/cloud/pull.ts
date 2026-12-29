import { useEffect, useRef, type RefObject } from "react";
import { LIVELY, project, rubber, Speed, Spring } from "../src/next/motion/spring";
import { calm, touch } from "./feel";

/** How far the paper is pulled before letting go means closing. */
const FAR = 150;

/**
 * A chat is a sheet of paper too: take it by its head and pull it down to put it away. It stays under the finger, and
 * `back` takes over from wherever it is, so the bot's face flies on from the hand to its place in the list.
 */
export function usePull(chat: RefObject<HTMLElement | null>, back: () => void) {
  const close = useRef(back);
  close.current = back;
  useEffect(() => {
    const root = chat.current;
    const head = root?.querySelector<HTMLElement>(".ph-chat-head");
    const paper = root?.querySelector<HTMLElement>(".ph-paper");
    if (!root || !head || !paper) return;
    const spring = new Spring(0, (y) => {
      paper.style.transform = y ? `translateY(${y}px)` : "";
      head.style.transform = y ? `translateY(${y * 0.55}px)` : "";
    });
    let hand: { id: number; x: number; y: number; from: number; speed: Speed; held: boolean; past: boolean } | null = null;
    const down = (e: PointerEvent) => {
      if (hand || e.button || (e.target as Element).closest("button")) return;
      hand = { id: e.pointerId, x: e.clientX, y: e.clientY, from: spring.value, speed: new Speed(), held: false, past: false };
      hand.speed.add(e.clientY, e.timeStamp);
      if (spring.value) spring.stop();
    };
    const move = (e: PointerEvent) => {
      if (!hand || hand.id !== e.pointerId) return;
      const [dx, dy] = [e.clientX - hand.x, e.clientY - hand.y];
      if (!hand.held) {
        if (Math.hypot(dx, dy) < 9) return;
        if (Math.abs(dx) > Math.abs(dy)) return void (hand = null);
        hand.held = true;
        hand.y = e.clientY;
        head.setPointerCapture(e.pointerId);
        // The keyboard would stand in the way of the paper.
        (document.activeElement as HTMLElement | null)?.blur?.();
      }
      hand.speed.add(e.clientY, e.timeStamp);
      const y = hand.from + e.clientY - hand.y;
      spring.hold(y < 0 ? rubber(y, 160) : y);
      if (y > FAR !== hand.past) {
        hand.past = !hand.past;
        touch("tick");
      }
    };
    const up = (e: PointerEvent) => {
      const h = hand;
      if (!h || h.id !== e.pointerId) return;
      hand = null;
      if (!h.held) return void (spring.value && spring.to(0, LIVELY));
      const v = e.type === "pointercancel" ? 0 : h.speed.now(e.timeStamp);
      if (e.type !== "pointercancel" && spring.value + project(v, 0.99) > FAR) close.current();
      else if (calm()) spring.hold(0);
      else spring.to(0, LIVELY, v);
    };
    head.addEventListener("pointerdown", down);
    head.addEventListener("pointermove", move);
    head.addEventListener("pointerup", up);
    head.addEventListener("pointercancel", up);
    return () => {
      spring.stop();
      head.removeEventListener("pointerdown", down);
      head.removeEventListener("pointermove", move);
      head.removeEventListener("pointerup", up);
      head.removeEventListener("pointercancel", up);
    };
  }, [chat]);
}
