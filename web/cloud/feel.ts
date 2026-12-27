import { flushSync } from "react-dom";
import { native } from "./embedded";

export const calm = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

/** A light touch in the hand: "tick" for a choice, "sent" for something that left, "good" and "bad" for how it went. */
export const touch = (kind: "tick" | "sent" | "good" | "bad") => native("haptic", kind);

type Doc = Document & { startViewTransition?: (fn: () => void) => { finished: Promise<void> } };

/** Changes the screen while this bot's face travels from where it is to where it will be. */
export function morph(botId: string, change: () => void) {
  const doc = document as Doc;
  if (!doc.startViewTransition || calm() || document.hidden) return change();
  const name = (value: string) => {
    const el = document.querySelector<HTMLElement>(`[data-face="${CSS.escape(botId)}"]`);
    if (el) el.style.viewTransitionName = value;
  };
  name("ph-face");
  void doc.startViewTransition(() => {
    name("");
    flushSync(change);
    name("ph-face");
  }).finished.catch(() => undefined).then(() => name(""));
}
