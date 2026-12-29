import { flushSync } from "react-dom";
import { rise, timing } from "../src/next/motion/move";
import { SOFT } from "../src/next/motion/spring";
import { native } from "./embedded";

export const calm = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

/** A light touch in the hand: "tick" for a choice, "sent" for something that left, "good" and "bad" for how it went. */
export const touch = (kind: "tick" | "sent" | "good" | "bad") => native("haptic", kind);

const GLIDE = timing(SOFT);

/**
 * Changes the screen while this bot's face travels from where it is to where it will be, and the paper with it.
 * The real face is never hidden by a style that something must take away again: only a running animation covers it.
 * The browser's own page transitions left faces blank in Android's web view.
 */
export function morph(botId: string, change: () => void) {
  if (calm() || document.hidden || typeof Element.prototype.animate !== "function") return change();
  const face = () => document.querySelector<HTMLElement>(`[data-face="${CSS.escape(botId)}"]`);
  const paper = () => document.querySelector<HTMLElement>(".ph-paper");
  const was = face();
  const from = was?.getBoundingClientRect();
  const ghost = was?.cloneNode(true) as HTMLElement | undefined;
  const paperFrom = paper()?.getBoundingClientRect().top;
  flushSync(change);
  const sheet = paper();
  if (sheet && paperFrom !== undefined) {
    const by = paperFrom - sheet.getBoundingClientRect().top;
    if (Math.abs(by) > 1) sheet.animate([{ transform: `translateY(${by}px)` }, { transform: "none" }], GLIDE);
  }
  // What is on the new screen comes up behind the paper, one after the other.
  document.querySelectorAll(".ph-chat-head > :not([data-face]), .ph-front-foot, .cloud-nav").forEach((el, i) => rise(el, 0, 14, 30 + i * 24));
  const now = face();
  const to = now?.getBoundingClientRect();
  if (!now || !ghost || !from?.width || !to?.width || from.bottom < 0 || from.top > innerHeight) return;
  ghost.removeAttribute("data-face");
  ghost.setAttribute("aria-hidden", "true");
  Object.assign(ghost.style, { position: "fixed", zIndex: "20", left: `${from.left}px`, top: `${from.top}px`, margin: "0", pointerEvents: "none", transformOrigin: "0 0" });
  (document.querySelector(".cloud") ?? document.body).append(ghost);
  now.animate([{ opacity: 0 }, { opacity: 0 }], { duration: GLIDE.duration - 20 });
  ghost.animate([{ transform: "none" }, { transform: `translate(${to.left - from.left}px, ${to.top - from.top}px) scale(${to.width / from.width})` }], { ...GLIDE, fill: "forwards" });
  setTimeout(() => ghost.remove(), GLIDE.duration);
}
