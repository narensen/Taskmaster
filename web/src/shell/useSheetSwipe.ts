// Drag-to-dismiss for the narrow-screen tools sheet. Only the grip starts a
// drag, so the sheet's scrollable body keeps native scrolling. The sheet
// follows the pointer from its live presentation value, resists upward past
// rest, and hands release velocity into a critically damped spring.

import { useEffect, useRef } from "react";

interface SheetSwipeOptions {
  open: boolean;
  panel: HTMLElement | null;
  backdrop: HTMLElement | null;
  onClose: () => void;
}

interface Sample {
  y: number;
  t: number;
}

const SLOP_PX = 6;
const DISMISS_FRACTION = 0.32;
const SPRING_RESPONSE = 0.32;
const DECELERATION = 0.998;
const SCRIM_ALPHA = 0.6;

function project(velocityPxPerSec: number): number {
  return (velocityPxPerSec / 1000) * (DECELERATION / (1 - DECELERATION));
}

function rubber(overshoot: number, dimension: number): number {
  const constant = 0.55;
  return (overshoot * dimension * constant) / (dimension + constant * Math.abs(overshoot));
}

const reducedMotion = () =>
  typeof window !== "undefined" &&
  (window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false);

export function useSheetSwipe({ open, panel, backdrop, onClose }: SheetSwipeOptions) {
  const close = useRef(onClose);
  close.current = onClose;

  useEffect(() => {
    if (!open || !panel) return;

    let height = panel.getBoundingClientRect().height || window.innerHeight * 0.84;
    let liveY = 0;
    let springRaf = 0;
    let activeId: number | null = null;
    let dragging = false;
    let downY = 0;
    let baseY = 0;
    let samples: Sample[] = [];
    let swallow: ((ev: Event) => void) | null = null;
    let swallowTimer = 0;

    const apply = (y: number) => {
      liveY = y;
      panel.style.transform = `translate3d(0, ${y}px, 0)`;
      if (!backdrop) return;
      const progress = Math.max(0, Math.min(1, 1 - y / (height * 0.92)));
      backdrop.style.backgroundColor = `rgba(0, 0, 0, ${(SCRIM_ALPHA * progress).toFixed(3)})`;
    };

    const stopSpring = () => {
      if (springRaf) cancelAnimationFrame(springRaf);
      springRaf = 0;
    };

    const clearInline = () => {
      stopSpring();
      panel.style.transform = "";
      panel.style.transition = "";
      panel.style.userSelect = "";
      panel.classList.remove("is-swiping");
      if (backdrop) backdrop.style.backgroundColor = "";
    };

    const currentY = (): number => {
      const transform = getComputedStyle(panel).transform;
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

    const settle = (targetY: number, velocity: number, dismiss: boolean) => {
      if (reducedMotion()) {
        if (dismiss) close.current();
        else {
          apply(0);
          clearInline();
        }
        return;
      }
      stopSpring();
      const omega = (2 * Math.PI) / (dismiss ? 0.3 : SPRING_RESPONSE);
      const x0 = liveY - targetY;
      const b = velocity + omega * x0;
      const start = performance.now();
      const tick = (frame: number) => {
        const t = Math.max(0, (frame - start) / 1000);
        const decay = Math.exp(-omega * t);
        const x = (x0 + b * t) * decay;
        const v = (b - omega * (x0 + b * t)) * decay;
        apply(targetY + x);
        if ((Math.abs(x) < 0.5 && Math.abs(v) < 10) || t > 0.85) {
          springRaf = 0;
          if (dismiss) close.current();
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
      height = panel!.getBoundingClientRect().height || height;
      const y = currentY();
      panel!.style.transition = "none";
      panel!.style.userSelect = "none";
      panel!.classList.add("is-swiping");
      liveY = y;
      baseY = y;
      downY = e.clientY;
      apply(y);
      if (e.pointerId >= 0) panel!.setPointerCapture?.(e.pointerId);
    }

    function onPointerDown(e: PointerEvent) {
      if (e.pointerType === "mouse" && e.button !== 0) return;
      if (activeId !== null) return;
      const target = e.target as Element | null;
      if (!target?.closest(".sheet-grip")) return;
      activeId = e.pointerId;
      dragging = false;
      downY = e.clientY;
      samples = [{ y: e.clientY, t: e.timeStamp }];
      window.addEventListener("pointermove", onPointerMove, { passive: false });
      window.addEventListener("pointerup", onPointerUp);
      window.addEventListener("pointercancel", onPointerCancel);
    }

    function onPointerMove(e: PointerEvent) {
      if (e.pointerId !== activeId) return;
      if (!dragging) {
        if (Math.abs(e.clientY - downY) < SLOP_PX) return;
        beginDrag(e);
      }
      if (e.cancelable) e.preventDefault();
      const raw = baseY + (e.clientY - downY);
      const y = raw < 0 ? -rubber(-raw, height) : Math.min(raw, height * 1.15);
      apply(y);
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
      const target = dismiss ? height * 1.08 : 0;
      resetTracking();
      if (panel!.hasPointerCapture?.(e.pointerId)) panel!.releasePointerCapture(e.pointerId);
      suppressNextClick();
      settle(target, v, dismiss);
    }

    function onPointerUp(e: PointerEvent) {
      finishGesture(e, false);
    }

    function onPointerCancel(e: PointerEvent) {
      finishGesture(e, true);
    }

    panel.addEventListener("pointerdown", onPointerDown);
    return () => {
      panel.removeEventListener("pointerdown", onPointerDown);
      resetTracking();
      if (swallow) window.removeEventListener("click", swallow, true);
      if (swallowTimer) window.clearTimeout(swallowTimer);
      swallow = null;
      swallowTimer = 0;
      clearInline();
    };
  }, [open, panel, backdrop]);
}
