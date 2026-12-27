import { memo, useCallback, useEffect, useRef, useState } from "react";
import type { Bot } from "../../api";
import { useAppearance } from "../store/appearance";
import { botPalette } from "../store/humanize";
import type { BotMoodState } from "../store/types";
import { useReel, wantReel, type ReelKind } from "../world/portraits";
import { BotMark } from "./BotMark";
import "./living-mark.css";

/** The bots at rest that may look around. One timer, one bot at a time: the list never moves all at once. */
const idlers = new Map<HTMLElement, () => void>();
let timer = 0;
function idle() {
  timer = window.setTimeout(() => {
    timer = 0;
    const root = document.documentElement.dataset;
    if (!document.hidden && root.talkOpen !== "true") {
      const all = [...idlers];
      const [el, look] = all[Math.floor(Math.random() * all.length)] ?? [];
      const box = el?.getBoundingClientRect();
      if (box && box.width > 0 && box.top >= 0 && box.bottom <= window.innerHeight) look!();
    }
    if (idlers.size) idle();
  }, 4200 + Math.random() * 3600);
}

/**
 * A bot in the list, alive: it greets the pointer, types while it works, jumps when it needs you, and spins when it is done.
 * Each move is a strip of 3D pictures that slides, so only the compositor works while it plays.
 */
export const LivingMark = memo(function LivingMark({ bot, state, size = 34 }: { bot: Bot; state: BotMoodState; size?: number }) {
  const root = useRef<HTMLSpanElement>(null);
  const { reducedMotion } = useAppearance();
  const { shape, body } = botPalette(bot);
  const [once, setOnce] = useState<ReelKind | null>(null);
  const [shown, setShown] = useState<string | null>(null);

  const was = useRef(state);
  useEffect(() => {
    if (was.current === "working" && state === "rest") setOnce("done");
    was.current = state;
  }, [state]);

  const loop: ReelKind | null = state === "working" ? "work" : state === "waiting" ? "wait" : null;
  const kind = reducedMotion ? null : (once ?? loop);
  const reel = useReel(shape, body, kind);
  const playing = reel !== null && shown === reel;

  useEffect(() => {
    const row = root.current?.closest("button");
    if (!row || reducedMotion) return;
    const hello = (e: PointerEvent) => e.pointerType !== "touch" && setOnce((now) => (now === "done" ? now : "hello"));
    row.addEventListener("pointerenter", hello);
    return () => {
      row.removeEventListener("pointerenter", hello);
    };
  }, [reducedMotion]);

  // Only warm the "done" reel for bots currently working, since only working bots can transition to done.
  useEffect(() => {
    if (state !== "working" || reducedMotion) return;
    const ahead = window.setTimeout(() => wantReel(shape, body, "done"), 1200);
    return () => window.clearTimeout(ahead);
  }, [state, reducedMotion, shape, body]);

  useEffect(() => {
    const el = root.current;
    if (!el || state !== "rest" || reducedMotion) return;
    idlers.set(el, () => setOnce((now) => now ?? "glance"));
    if (!timer) idle();
    return () => {
      idlers.delete(el);
      if (idlers.size || !timer) return;
      window.clearTimeout(timer);
      timer = 0;
    };
  }, [state, reducedMotion]);

  // A move that never came, because there is no 3D here, must not hold up the next one.
  useEffect(() => {
    if (!once) return;
    const t = window.setTimeout(() => setOnce(null), 2600);
    return () => window.clearTimeout(t);
  }, [once]);
  const ended = useCallback(() => setOnce(null), []);

  return (
    <span ref={root} className={`tm-living ${playing ? "is-playing" : ""}`} data-move={kind ?? undefined}>
      <BotMark bot={bot} state={state} size={size} />
      {reel && (
        <span className={`tm-reel is-${kind}`} aria-hidden>
          <img key={reel} src={reel} alt="" draggable={false} onLoad={() => setShown(reel)} onAnimationEnd={once ? ended : undefined} />
        </span>
      )}
    </span>
  );
});
