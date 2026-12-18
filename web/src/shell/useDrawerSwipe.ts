// Drag-to-close for the narrow-screen navigation drawer. The drawer follows the
// pointer 1:1 from wherever it currently is on screen (including mid-animation),
// resists past the open edge, and hands release velocity into a critically damped
// spring that settles to the nearer snap point.

import { useEffect, type RefObject } from "react";

interface DrawerSwipeOptions {
  open: boolean;
  enabled: boolean;
  motion: boolean;
  panelRef: RefObject<HTMLElement | null>;
  backdropRef: RefObject<HTMLElement | null>;
  onClose: () => void;
}

/** Trailing 120ms of pointer positions, for release velocity in px/ms. */
interface Sample {
  x: number;
  t: number;
}

const SLOP_PX = 8;
const CLOSED_FRACTION = 1.05;
const SPRING_RESPONSE = 0.34;

/** Apple's exponential-decay momentum projection (deceleration 0.998). */
function project(velocityPxPerSec: number): number {
  const decel = 0.998;
  return (velocityPxPerSec / 1000) * (decel / (1 - decel));
}

export function useDrawerSwipe({
  open,
  enabled,
  motion,
  panelRef,
  backdropRef,
  onClose,
}: DrawerSwipeOptions) {
  useEffect(() => {
    const panel = panelRef.current;
    if (!enabled || !open || !panel) return;
    const backdrop = backdropRef.current;

    let width = panel.getBoundingClientRect().width || panel.offsetWidth || 320;
    let liveX = 0;

    // rAF spring state
    let springRaf = 0;

    // Pointer gesture state
    let activeId: number | null = null;
    let dragging = false;
    let downX = 0;
    let downY = 0;
    let anchorX = 0;
    let anchorBaseX = 0;
    let samples: Sample[] = [];
    let swallowTimer = 0;
    let swallow: ((ev: Event) => void) | null = null;

    const applyX = (x: number, w: number) => {
      liveX = x;
      panel.style.transform = `translate3d(${x}px, 0, 0)`;
      if (backdrop) {
        const progress = Math.max(0, Math.min(1, 1 + x / w));
        backdrop.style.opacity = String(progress);
      }
    };

    const stopSpring = () => {
      if (springRaf) cancelAnimationFrame(springRaf);
      springRaf = 0;
    };

    const clearInline = () => {
      stopSpring();
      panel.style.transition = "";
      panel.style.transform = "";
      panel.style.userSelect = "";
      panel.classList.remove("is-swiping");
      if (backdrop) {
        backdrop.style.transition = "";
        backdrop.style.opacity = "";
        backdrop.style.animation = "";
      }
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

    const settle = (targetX: number, velocityPxPerSec: number, fromX: number) => {
      if (!motion) {
        if (targetX < 0) {
          onClose();
        } else {
          clearInline();
        }
        return;
      }
      stopSpring();
      const omega = (2 * Math.PI) / SPRING_RESPONSE;
      const displacement0 = fromX - targetX;
      const b = velocityPxPerSec + omega * displacement0;
      const start = performance.now();
      panel.style.transition = "none";
      if (backdrop) backdrop.style.transition = "none";

      const tick = (frame: number) => {
        const t = Math.max(0, (frame - start) / 1000);
        const decay = Math.exp(-omega * t);
        const displacement = (displacement0 + b * t) * decay;
        const x = targetX + displacement;
        const v = (velocityPxPerSec - omega * b * t) * decay;
        applyX(x, width);
        if ((Math.abs(displacement) < 0.5 && Math.abs(v) < 12) || t > 1) {
          springRaf = 0;
          applyX(targetX, width);
          if (targetX < 0) {
            // The state cleanup clears the inline transform after React removes
            // `.open`; until then keep the drawer parked off-screen.
            onClose();
          } else {
            clearInline();
          }
          return;
        }
        springRaf = requestAnimationFrame(tick);
      };
      springRaf = requestAnimationFrame(tick);
    };

    const velocityPxPerSec = (now: number): number => {
      const recent = samples.filter((s) => now - s.t <= 120);
      if (recent.length < 2) return 0;
      const first = recent[0]!;
      const last = recent[recent.length - 1]!;
      const dt = last.t - first.t;
      if (dt <= 0 || now - last.t > 80) return 0;
      return ((last.x - first.x) / dt) * 1000;
    };

    function beginDrag(clientX: number, pointerId: number) {
      dragging = true;
      stopSpring();
      const cs = getComputedStyle(panel!);
      width = panel!.getBoundingClientRect().width || width;
      let computedX = liveX;
      if (cs.transform && cs.transform !== "none") {
        const m = new DOMMatrixReadOnly(cs.transform);
        if (Number.isFinite(m.m41)) computedX = m.m41;
      }
      liveX = computedX;
      anchorX = clientX;
      anchorBaseX = computedX;
      panel!.style.transition = "none";
      panel!.style.userSelect = "none";
      panel!.style.transform = `translate3d(${computedX}px, 0, 0)`;
      panel!.classList.add("is-swiping");
      if (backdrop) {
        const bcs = getComputedStyle(backdrop);
        const currentOpacity = Number.parseFloat(bcs.opacity);
        backdrop.style.animation = "none";
        backdrop.style.transition = "none";
        backdrop.style.opacity = Number.isFinite(currentOpacity) ? String(currentOpacity) : "1";
      }
      if (pointerId >= 0) panel!.setPointerCapture?.(pointerId);
    }

    function onPointerDown(e: PointerEvent) {
      if (e.pointerType === "mouse" && e.button !== 0) return;
      if (activeId !== null) return;
      activeId = e.pointerId;
      dragging = false;
      downX = e.clientX;
      downY = e.clientY;
      samples = [{ x: e.clientX, t: e.timeStamp }];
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
        if (Math.abs(dx) <= Math.abs(dy) * 1.15) {
          resetTracking();
          return;
        }
        beginDrag(e.clientX, e.pointerId);
      }
      if (e.cancelable) e.preventDefault();
      const dx = e.clientX - anchorX;
      let x = anchorBaseX + dx;
      if (x > 0) {
        // Rubber band past the open edge.
        x = (1 - Math.exp(-x / (width * 0.55))) * (width * 0.22);
      } else {
        x = Math.max(x, -width * CLOSED_FRACTION);
      }
      applyX(x, width);
      const now = e.timeStamp;
      samples.push({ x: e.clientX, t: now });
      while (samples.length > 2 && now - samples[0]!.t > 150) samples.shift();
    }

    function finishGesture(e: PointerEvent, cancelled: boolean) {
      if (e.pointerId !== activeId) return;
      if (!dragging) {
        resetTracking();
        return;
      }
      const v = cancelled ? 0 : velocityPxPerSec(e.timeStamp);
      const projected = liveX + (cancelled ? 0 : project(v));
      const target = !cancelled && projected < -width * 0.5 ? -width * CLOSED_FRACTION : 0;
      const fromX = liveX;
      resetTracking();
      if (panel!.hasPointerCapture?.(e.pointerId)) panel!.releasePointerCapture(e.pointerId);
      panel!.classList.remove("is-swiping");
      panel!.style.userSelect = "";
      suppressNextClick();
      settle(target, v, fromX);
    }

    function onPointerUp(e: PointerEvent) {
      finishGesture(e, false);
    }

    function onPointerCancel(e: PointerEvent) {
      finishGesture(e, true);
    }

    // Native link dragging cancels the active pointer before the drawer can settle.
    const preventLinkDrag = (event: DragEvent) => {
      if (activeId !== null && event.target instanceof Element && event.target.closest("a, img")) {
        event.preventDefault();
      }
    };
    panel.addEventListener("dragstart", preventLinkDrag);
    panel.addEventListener("pointerdown", onPointerDown);
    return () => {
      panel.removeEventListener("dragstart", preventLinkDrag);
      panel.removeEventListener("pointerdown", onPointerDown);
      resetTracking();
      if (swallow) window.removeEventListener("click", swallow, true);
      if (swallowTimer) window.clearTimeout(swallowTimer);
      swallow = null;
      swallowTimer = 0;
      clearInline();
    };
  }, [open, enabled, motion, panelRef, backdropRef, onClose]);
}
