import { memo, useCallback, useEffect, useRef, useState } from "react";
import type { Bot } from "../../api";
import { useAppearance } from "../store/appearance";
import { botPalette } from "../store/humanize";
import type { BotMoodState } from "../store/types";
import { hasReel, useReel, wantReel, type ReelKind } from "../world/portraits";
import { BotMark } from "./BotMark";
import "./living-mark.css";

interface IdlerEntry {
  visible: boolean;
  look: (() => void) | null;
}

/** The bots at rest that may look around, plus shared visibility tracking for pausing offscreen reels. */
const tracked = new Map<HTMLElement, IdlerEntry>();
let timer = 0;
let observer: IntersectionObserver | null = null;
let visibilityBound = false;

function stopIdleTimer() {
  if (timer) {
    window.clearTimeout(timer);
    timer = 0;
  }
}

function hasIdlers(): boolean {
  for (const entry of tracked.values()) {
    if (entry.look) return true;
  }
  return false;
}

function idle() {
  if (timer || document.hidden || !hasIdlers()) return;
  timer = window.setTimeout(() => {
    timer = 0;
    if (document.hidden) return;
    const root = document.documentElement.dataset;
    if (root.talkOpen !== "true") {
      const visibleIdlers: (() => void)[] = [];
      for (const entry of tracked.values()) {
        if (entry.visible && entry.look) visibleIdlers.push(entry.look);
      }
      const look = visibleIdlers[Math.floor(Math.random() * visibleIdlers.length)];
      look?.();
    }
    if (hasIdlers()) idle();
  }, 4200 + Math.random() * 3600);
}

function onVisibilityChange() {
  if (document.hidden) stopIdleTimer();
  else if (hasIdlers()) idle();
}

function ensureRuntime() {
  if (typeof window === "undefined") return;
  if (!visibilityBound) {
    visibilityBound = true;
    document.addEventListener("visibilitychange", onVisibilityChange);
  }
  if (!observer && typeof IntersectionObserver !== "undefined") {
    observer = new IntersectionObserver((entries) => {
      for (const item of entries) {
        const el = item.target as HTMLElement;
        const entry = tracked.get(el);
        if (!entry) continue;
        entry.visible = item.isIntersecting;
        el.classList.toggle("is-offscreen", !item.isIntersecting);
      }
    });
  }
}

function cleanupRuntimeIfEmpty() {
  if (tracked.size > 0) return;
  stopIdleTimer();
  if (observer) {
    observer.disconnect();
    observer = null;
  }
  if (visibilityBound) {
    document.removeEventListener("visibilitychange", onVisibilityChange);
    visibilityBound = false;
  }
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
    if (!el) return;
    ensureRuntime();
    const canGlance = state === "rest" && !reducedMotion;
    const look = canGlance
      ? () => {
          // Only play cached glance reels; never bake uncached 3D strips in the background while idle.
          if (hasReel(shape, body, "glance")) setOnce((now) => now ?? "glance");
        }
      : null;
    tracked.set(el, { visible: true, look });
    observer?.observe(el);
    if (look) idle();
    return () => {
      el.classList.remove("is-offscreen");
      tracked.delete(el);
      observer?.unobserve(el);
      if (!hasIdlers()) stopIdleTimer();
      cleanupRuntimeIfEmpty();
    };
  }, [state, reducedMotion, shape, body]);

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
