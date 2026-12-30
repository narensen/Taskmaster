import { memo, useEffect, useRef, type CSSProperties, type ReactNode, type RefObject } from "react";
import type { Bot } from "../../api";
import { botPalette } from "../store/humanize";
import type { BotMoodState, BotShape } from "../store/types";
import { usePortrait } from "../world/portraits";
import { CHARACTERS } from "./characters";

const DARK_EYES = "#151412";
const BLINK_WAIT_MS = 5760;
const BLINK_DURATION_MS = 240;

interface TrackedMark {
  visible: boolean;
  rest: boolean;
  eyes: HTMLSpanElement | null;
}

// One shared blink timer (~1 tick / 5.76 s) and one shared IntersectionObserver across all mounted marks.
const tracked = new Map<HTMLElement, TrackedMark>();
let blinkTimer: number | null = null;
let blinkClearTimer: number | null = null;
let observer: IntersectionObserver | null = null;
let visibilityBound = false;

function isMotionReduced(): boolean {
  if (typeof window === "undefined") return false;
  return (
    document.documentElement.dataset.motion === "reduced" ||
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

function clearBlinking() {
  if (blinkClearTimer !== null) {
    window.clearTimeout(blinkClearTimer);
    blinkClearTimer = null;
  }
  for (const entry of tracked.values()) {
    entry.eyes?.classList.remove("is-blinking");
  }
}

function stopBlinkSchedule() {
  if (blinkTimer !== null) {
    window.clearTimeout(blinkTimer);
    blinkTimer = null;
  }
  clearBlinking();
}

function hasRestingMarks(): boolean {
  for (const entry of tracked.values()) {
    if (entry.rest && entry.eyes) return true;
  }
  return false;
}

function scheduleBlink() {
  if (blinkTimer !== null || typeof window === "undefined") return;
  if (document.hidden || !hasRestingMarks()) return;
  blinkTimer = window.setTimeout(() => {
    blinkTimer = null;
    if (document.hidden || !hasRestingMarks()) return;
    if (!isMotionReduced()) {
      const talkOpen = document.documentElement.dataset.talkOpen === "true";
      let blinked = false;
      for (const [el, entry] of tracked) {
        if (!entry.rest || !entry.visible || !entry.eyes) continue;
        if (talkOpen && !el.closest(".tm-talk")) continue;
        entry.eyes.classList.add("is-blinking");
        blinked = true;
      }
      if (blinked) {
        blinkClearTimer = window.setTimeout(() => {
          blinkClearTimer = null;
          for (const entry of tracked.values()) {
            entry.eyes?.classList.remove("is-blinking");
          }
        }, BLINK_DURATION_MS);
      }
    }
    scheduleBlink();
  }, BLINK_WAIT_MS);
}

function onVisibilityChange() {
  if (document.hidden) {
    document.documentElement.dataset.tmHidden = "true";
    stopBlinkSchedule();
  } else {
    delete document.documentElement.dataset.tmHidden;
    scheduleBlink();
  }
}

function ensureRuntime() {
  if (typeof window === "undefined") return;
  if (!visibilityBound) {
    visibilityBound = true;
    document.addEventListener("visibilitychange", onVisibilityChange);
    if (document.hidden) document.documentElement.dataset.tmHidden = "true";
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
  stopBlinkSchedule();
  if (observer) {
    observer.disconnect();
    observer = null;
  }
  if (visibilityBound) {
    document.removeEventListener("visibilitychange", onVisibilityChange);
    visibilityBound = false;
    delete document.documentElement.dataset.tmHidden;
  }
}

function registerMark(el: HTMLElement, rest: boolean, eyes: HTMLSpanElement | null) {
  ensureRuntime();
  tracked.set(el, { visible: true, rest, eyes });
  observer?.observe(el);
  if (rest) scheduleBlink();
}

function unregisterMark(el: HTMLElement) {
  const entry = tracked.get(el);
  entry?.eyes?.classList.remove("is-blinking");
  el.classList.remove("is-offscreen");
  tracked.delete(el);
  observer?.unobserve(el);
  if (!hasRestingMarks()) stopBlinkSchedule();
  cleanupRuntimeIfEmpty();
}

export function eyeInk(hex: string): string {
  const clean = hex.replace("#", "");
  if (/^[0-9a-fA-F]{6}$/.test(clean)) {
    const [r, g, b] = [0, 2, 4].map((i) => parseInt(clean.slice(i, i + 2), 16) / 255) as [number, number, number];
    if (0.2126 * r + 0.7152 * g + 0.0722 * b < 0.24) return "#F7F6F2";
  }
  return DARK_EYES;
}

function pct(units: number): string {
  return `${(units / 48) * 100}%`;
}

function ClosedEyes({ state, x, y, gap, scale, color }: { state: "asleep" | "stopped"; x: number; y: number; gap: number; scale: number; color: string }) {
  const at = [x - gap, x + gap];
  const r = 1.8 * scale;
  const bend = state === "asleep" ? r * 1.2 : 0;
  return (
    <g className={`tm-eyes tm-eyes-${state}`} stroke={color} strokeWidth={1.35 * scale} strokeLinecap="round" fill="none">
      {at.map((c) => <path key={c} d={`M ${c - r} ${y} Q ${c} ${y + bend} ${c + r} ${y}`} />)}
    </g>
  );
}

function PartLayer({ kind, origin, children }: { kind: "top" | "side"; origin?: string; children: ReactNode }) {
  return (
    <span
      className={`tm-bot-layer tm-part-${kind}`}
      style={origin ? { transformOrigin: origin } : undefined}
      aria-hidden="true"
    >
      <svg className="tm-bot-svg" viewBox="0 0 48 48" aria-hidden="true">
        {children}
      </svg>
    </span>
  );
}

export const BotMark = memo(function BotMark({
  bot,
  shape: shapeProp,
  color: colorProp,
  state = "rest",
  size = 32,
  label,
  deleted = false,
  flat = false,
  markRef,
  mouthRef,
}: {
  bot?: Pick<Bot, "id" | "name" | "model_3d" | "avatar" | "colors"> | null;
  shape?: BotShape;
  color?: string;
  state?: BotMoodState;
  size?: number;
  label?: string;
  deleted?: boolean;
  flat?: boolean;
  markRef?: RefObject<HTMLSpanElement | null>;
  mouthRef?: RefObject<HTMLSpanElement | null>;
}) {
  const rootRef = useRef<HTMLSpanElement>(null);
  const eyesRef = useRef<HTMLSpanElement>(null);
  const palette = botPalette(bot);
  const shape = shapeProp ?? palette.shape;
  const fill = colorProp ?? palette.body;
  // Small bots in lists are 3D stills. Flat marks and large moving marks render the SVG directly.
  const portrait = usePortrait(shape, fill, state, deleted || flat || size >= 40 || Boolean(markRef));
  const active = !deleted && !portrait && state !== "stopped";
  const isRest = !deleted && !portrait && state === "rest";

  useEffect(() => {
    const el = rootRef.current;
    if (!el || !active) return;
    registerMark(el, isRest, isRest ? eyesRef.current : null);
    return () => unregisterMark(el);
  }, [active, isRest]);

  const setRootRef = (el: HTMLSpanElement | null) => {
    rootRef.current = el;
    if (markRef) markRef.current = el;
  };

  const named = {
    role: label ? "img" : undefined,
    "aria-label": label,
    "aria-hidden": label ? undefined : true,
  };

  if (deleted) {
    return (
      <svg
        className="tm-bot-mark is-stopped"
        viewBox="0 0 24 24"
        width={size}
        height={size}
        style={{ "--mark-size": `${size}px` } as CSSProperties}
        {...named}
      >
        <circle cx="12" cy="12" r="8.6" fill="none" stroke="currentColor" strokeOpacity="0.4" strokeWidth="1.5" strokeDasharray="2.5 2.5" />
        <line x1="8.5" y1="12" x2="10.8" y2="12" stroke="currentColor" strokeOpacity="0.5" strokeWidth="1.4" strokeLinecap="round" />
        <line x1="13.2" y1="12" x2="15.5" y2="12" stroke="currentColor" strokeOpacity="0.5" strokeWidth="1.4" strokeLinecap="round" />
      </svg>
    );
  }

  if (portrait) {
    return (
      <span
        ref={setRootRef}
        className={`tm-bot-mark is-${state} is-solid`}
        data-bot-state={state}
        data-character={shape}
        style={{ "--mark-body": fill, "--mark-size": `${size}px` } as CSSProperties}
        {...named}
      >
        <img className="tm-bot-portrait" src={portrait} alt="" draggable={false} />
      </span>
    );
  }

  const { backTop, backSide, back, body, front, frontSide, frontTop, topOrigin, sideOrigin, eyes, mouth, pale } = CHARACTERS[shape];
  const x = eyes.x ?? 24;
  const ink = shape === "chad" ? "#FFFDF5" : pale ? DARK_EYES : eyeInk(fill);
  const { y: mouthY, scale: mouthScale } = mouth ?? { y: eyes.y + 4.8 * eyes.scale, scale: eyes.scale };
  const eyeY = state === "speaking" ? eyes.y - (mouth ? 1.7 : 1) * eyes.scale : eyes.y;
  const closed = state === "asleep" || state === "stopped";
  const eyeW = 2.3 * eyes.scale;
  const eyeH = (state === "waiting" || state === "listening" ? 5.1 : state === "working" ? 3.6 : 4.4) * eyes.scale;
  const eyeTop = eyeY - eyeH / 2 - (state === "waiting" ? 0.5 * eyes.scale : 0);
  const mouthRx = 1.9 * mouthScale;
  const mouthRy = 1.7 * mouthScale;

  return (
    <span
      ref={setRootRef}
      className={`tm-bot-mark is-${state}`}
      data-bot-state={state}
      data-character={shape}
      style={{ "--mark-body": fill, "--mark-size": `${size}px` } as CSSProperties}
      {...named}
    >
      {backSide && <PartLayer kind="side" origin={sideOrigin}>{backSide}</PartLayer>}
      {backTop && <PartLayer kind="top" origin={topOrigin}>{backTop}</PartLayer>}
      <svg className="tm-bot-svg" viewBox="0 0 48 48" aria-hidden="true">
        {back}
        {body}
        {front}
        {closed && <ClosedEyes state={state} x={x} y={eyeY} gap={eyes.gap} scale={eyes.scale} color={ink} />}
      </svg>
      {frontSide && <PartLayer kind="side" origin={sideOrigin}>{frontSide}</PartLayer>}
      {frontTop && <PartLayer kind="top" origin={topOrigin}>{frontTop}</PartLayer>}
      {!closed && (
        <span
          ref={eyesRef}
          className={`tm-bot-layer tm-eyes tm-eyes-${state}`}
          style={{ transformOrigin: `${pct(x)} ${pct(eyeTop + eyeH / 2)}` }}
          aria-hidden="true"
        >
          <span
            className="tm-eye"
            style={{
              left: pct(x - eyes.gap - eyeW / 2),
              top: pct(eyeTop),
              width: pct(eyeW),
              height: pct(eyeH),
              backgroundColor: ink,
            }}
          />
          <span
            className="tm-eye"
            style={{
              left: pct(x + eyes.gap - eyeW / 2),
              top: pct(eyeTop),
              width: pct(eyeW),
              height: pct(eyeH),
              backgroundColor: ink,
            }}
          />
        </span>
      )}
      {state === "speaking" && (
        <span
          ref={mouthRef}
          className="tm-mouth"
          style={{
            left: pct(x - mouthRx),
            top: pct(mouthY - mouthRy),
            width: pct(mouthRx * 2),
            height: pct(mouthRy * 2),
            backgroundColor: ink,
          }}
          aria-hidden="true"
        />
      )}
    </span>
  );
});
