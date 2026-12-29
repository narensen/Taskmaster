// Drag-to-dismiss for the phone's bottom sheets. The sheet follows the pointer
// 1:1 from wherever it currently is on screen (including mid-spring), resists
// past the top edge, hands release velocity into a critically damped spring,
// and decides dismiss or settle from the projected resting position.

import { useLayoutEffect, useRef, type RefObject } from "react";
import { stepBack, stepUp } from "./depth";
import { touch } from "./feel";

interface Sample {
  y: number;
  t: number;
}

const SLOP_PX = 6;
const DISMISS_FRACTION = 0.32;
const SPRING_RESPONSE = 0.32;
const DECELERATION = 0.998;
const SCRIM_ALPHA = 0.53;

function project(velocityPxPerSec: number): number {
  return (velocityPxPerSec / 1000) * (DECELERATION / (1 - DECELERATION));
}

/** Rubber band past an edge: more drag, less movement. */
function rubber(overshoot: number, dimension: number): number {
  const constant = 0.55;
  return (overshoot * dimension * constant) / (dimension + constant * Math.abs(overshoot));
}

const reducedMotion = () =>
  typeof window !== "undefined" &&
  (window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false);

export function useSheetDismiss(
  sheetRef: RefObject<HTMLElement | null>,
  veilRef: RefObject<HTMLElement | null>,
  onClose: () => void,
  /** The app behind it steps back as it comes up, and it comes up on the same spring it goes down on. */
  deep = false,
): () => void {
  const away = useRef<() => void>(() => close.current());
  const close = useRef(onClose);
  close.current = onClose;

  useLayoutEffect(() => {
    const sheet = sheetRef.current;
    if (!sheet) return;
    const veil = veilRef.current;

    let height = sheet.getBoundingClientRect().height || window.innerHeight * 0.8;
    let liveY = 0;
    let springRaf = 0;
    let activeId: number | null = null;
    let dragging = false;
    let downX = 0;
    let downY = 0;
    let baseY = 0;
    let samples: Sample[] = [];
    let swallow: ((ev: Event) => void) | null = null;
    let swallowTimer = 0;

    const apply = (y: number) => {
      liveY = y;
      if (deep) stepBack(sheet, Math.max(0, Math.min(1, 1 - y / height)));
      sheet.style.transform = `translate3d(0, ${y}px, 0)`;
      if (!veil) return;
      const progress = Math.max(0, Math.min(1, 1 - y / (height * 0.92)));
      veil.style.backgroundColor = `rgba(0, 0, 0, ${(SCRIM_ALPHA * progress).toFixed(3)})`;
    };

    const stopSpring = () => {
      if (springRaf) cancelAnimationFrame(springRaf);
      springRaf = 0;
    };

    const clearInline = () => {
      stopSpring();
      sheet.style.transform = "";
      sheet.style.transition = "";
      sheet.style.userSelect = "";
      sheet.classList.remove("is-dragging");
      if (veil) veil.style.backgroundColor = "";
    };

    const currentY = (): number => {
      const transform = getComputedStyle(sheet).transform;
      if (transform && transform !== "none") {
        const matrix = new DOMMatrixReadOnly(transform);
        if (Number.isFinite(matrix.m42)) return matrix.m42;
      }
      return liveY;
    };

    const velocityY = (now: number): number => {
      const recent = samples.filter((s) => now - s.t <= 120);
      if (recent.length < 2) return 0;
      const first = recent[0]!;
      const last = recent[recent.length - 1]!;
      const dt = last.t - first.t;
      if (dt <= 0 || now - last.t > 80) return 0;
      return ((last.y - first.y) / dt) * 1000;
    };

    const suppressNextClick = () => {
      if (swallow) window.removeEventListener("click", swallow, true);
      if (swallowTimer) window.clearTimeout(swallowTimer);
      swallow = (ev: Event) => {
        ev.preventDefault();
        ev.stopPropagation();
      };
      window.addEventListener("click", swallow, true);
      swallowTimer = window.setTimeout(() => {
        if (swallow) window.removeEventListener("click", swallow, true);
        swallow = null;
        swallowTimer = 0;
      }, 80);
    };

    let leaving = false;
    let ticked = false;
    const finish = () => {
      // Leave the sheet where the spring parked it; the effect cleanup clears
      // inline styles once React removes it, so it never flashes back to rest.
      close.current();
    };

    const settle = (targetY: number, velocity: number, dismiss: boolean) => {
      if (reducedMotion()) {
        if (dismiss) finish();
        else {
          apply(0);
          clearInline();
        }
        return;
      }
      stopSpring();
      const omega = (2 * Math.PI) / (dismiss ? 0.3 : SPRING_RESPONSE);
      const from = liveY;
      const x0 = from - targetY;
      const b = velocity + omega * x0;
      const start = performance.now();
      sheet.style.transition = "none";
      const tick = (frame: number) => {
        const t = Math.max(0, (frame - start) / 1000);
        const decay = Math.exp(-omega * t);
        const x = (x0 + b * t) * decay;
        const v = (b - omega * (x0 + b * t)) * decay;
        apply(targetY + x);
        if ((Math.abs(x) < 0.5 && Math.abs(v) < 10) || t > 0.85) {
          springRaf = 0;
          if (dismiss) finish();
          else {
            apply(0);
            clearInline();
          }
          return;
        }
        springRaf = requestAnimationFrame(tick);
      };
      springRaf = requestAnimationFrame(tick);
    };

    const removeMoveListeners = () => {
      window.removeEventListener("pointermove", onPointerMove);
      window.removeEventListener("pointerup", onPointerUp);
      window.removeEventListener("pointercancel", onPointerCancel);
    };

    const resetTracking = () => {
      removeMoveListeners();
      activeId = null;
      dragging = false;
      samples = [];
    };

    function beginDrag(e: PointerEvent) {
      dragging = true;
      stopSpring();
      height = sheet!.getBoundingClientRect().height || height;
      const y = currentY();
      sheet!.style.animation = "none";
      sheet!.style.transition = "none";
      sheet!.style.userSelect = "none";
      if (veil) veil.style.animation = "none";
      sheet!.classList.add("is-dragging");
      liveY = y;
      baseY = y;
      downX = e.clientX;
      downY = e.clientY;
      apply(y);
      if (e.pointerId >= 0) sheet!.setPointerCapture?.(e.pointerId);
    }

    function onPointerDown(e: PointerEvent) {
      const target = e.target as Element | null;
      if (!target) return;
      if (e.pointerType === "mouse" && e.button !== 0) return;
      if (activeId !== null) return;
      if (target.closest("button, input, textarea, select, a, label, [contenteditable='true']")) return;
      // The handle and the sheet header (or the call screen) drag; scrollable
      // content keeps its native scroll until the sheet is at rest.
      const handle = target.closest(".sheet-grip");
      const header = target.closest(".cloud-sheet > header, .phone-call");
      if (!handle && !header) return;
      activeId = e.pointerId;
      dragging = false;
      downX = e.clientX;
      downY = e.clientY;
      samples = [{ y: e.clientY, t: e.timeStamp }];
      window.addEventListener("pointermove", onPointerMove, { passive: false });
      window.addEventListener("pointerup", onPointerUp);
      window.addEventListener("pointercancel", onPointerCancel);
    }

    function onPointerMove(e: PointerEvent) {
      if (e.pointerId !== activeId) return;
      if (!dragging) {
        const dx = e.clientX - downX;
        const dy = e.clientY - downY;
        if (dx * dx + dy * dy < SLOP_PX * SLOP_PX) return;
        if (Math.abs(dx) > Math.abs(dy) * 1.1) {
          resetTracking();
          return;
        }
        beginDrag(e);
      }
      if (e.cancelable) e.preventDefault();
      const raw = baseY + (e.clientY - downY);
      // Pulling up past the resting position resists instead of tearing away.
      const y = raw < 0 ? -rubber(-raw, height) : Math.min(raw, height * 1.15);
      apply(y);
      // One tick in the hand where letting go starts to mean closing, and where it stops.
      if (y > height * DISMISS_FRACTION !== ticked) {
        ticked = !ticked;
        touch("tick");
      }
      const now = e.timeStamp;
      samples.push({ y: e.clientY, t: now });
      while (samples.length > 2 && now - samples[0]!.t > 150) samples.shift();
    }

    function finishGesture(e: PointerEvent, cancelled: boolean) {
      if (e.pointerId !== activeId) return;
      if (!dragging) {
        resetTracking();
        return;
      }
      const v = cancelled ? 0 : velocityY(e.timeStamp);
      const projected = liveY + (cancelled ? 0 : project(v));
      const dismiss = !cancelled && projected > height * DISMISS_FRACTION;
      leaving = dismiss;
      const target = dismiss ? height * 1.08 : 0;
      resetTracking();
      if (sheet!.hasPointerCapture?.(e.pointerId)) sheet!.releasePointerCapture(e.pointerId);
      suppressNextClick();
      settle(target, v, dismiss);
    }

    function onPointerUp(e: PointerEvent) {
      finishGesture(e, false);
    }

    function onPointerCancel(e: PointerEvent) {
      finishGesture(e, true);
    }

    function onVeilClick(e: MouseEvent) {
      if (e.target === veil && activeId === null) away.current();
    }

    function onKeyDown(e: KeyboardEvent) {
      if (e.key === "Escape" && activeId === null) away.current();
    }

    away.current = () => {
      if (leaving) return;
      if (!deep || reducedMotion() || document.hidden) return finish();
      leaving = true;
      height = sheet.getBoundingClientRect().height || height;
      settle(height * 1.08, 0, true);
    };
    if (deep && !reducedMotion() && !document.hidden) {
      apply(height);
      settle(0, 0, false);
    } else if (deep) stepBack(sheet, 1);
    sheet.addEventListener("pointerdown", onPointerDown);
    veil?.addEventListener("click", onVeilClick);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      sheet.removeEventListener("pointerdown", onPointerDown);
      veil?.removeEventListener("click", onVeilClick);
      document.removeEventListener("keydown", onKeyDown);
      resetTracking();
      if (swallow) window.removeEventListener("click", swallow, true);
      if (swallowTimer) window.clearTimeout(swallowTimer);
      swallow = null;
      swallowTimer = 0;
      clearInline();
      if (deep) stepUp(sheet);
    };
  }, [deep, sheetRef, veilRef]);
  return useRef(() => away.current()).current;
}
