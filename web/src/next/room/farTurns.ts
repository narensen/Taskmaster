/**
 * The browser skips turns that are out of view, and needs to know how tall they are. A guess moves the
 * text under a scrolling hand, so each finished turn is measured once, whole, and only then may be skipped.
 *
 * One observer per conversation, one answer per turn, and again for all when the width changes.
 */
const rooms = new WeakMap<Element, Room>();

const REMEASURE_BATCH = 6;

class Room {
  private readonly turns = new Set<HTMLElement>();
  private readonly scroller: HTMLElement;
  private width = 0;
  private pending: HTMLElement[] = [];
  private rafId: number | null = null;
  // Its first answer carries the size without asking for a layout.
  private readonly measure = new IntersectionObserver((all) => {
    for (const { target, boundingClientRect: box } of all) {
      if (box.height <= 0) continue;
      const el = target as HTMLElement;
      this.measure.unobserve(el);
      el.style.containIntrinsicBlockSize = `auto ${box.height}px`;
      el.style.contentVisibility = "auto";
    }
  });
  private readonly size = new ResizeObserver((entries) => {
    const was = this.width;
    const next = Math.round(entries[0]?.contentRect.width ?? this.scroller.clientWidth);
    this.width = next;
    if (!was || was === next) return;
    // Text wraps differently now. Re-measure in small rAF batches prioritized near the viewport
    // so opening LiveWindow or resizing never strips all turns in a single synchronous layout.
    this.scheduleRemeasure();
  });

  constructor(scroller: HTMLElement) {
    this.scroller = scroller;
    this.size.observe(scroller);
  }
  add(el: HTMLElement) {
    this.turns.add(el);
    this.measure.observe(el);
  }
  drop(el: HTMLElement) {
    this.turns.delete(el);
    this.measure.unobserve(el);
    this.whole(el);
    if (this.turns.size) return;
    this.cancelRemeasure();
    this.measure.disconnect();
    this.size.disconnect();
    rooms.delete(this.scroller);
  }
  private cancelRemeasure() {
    if (this.rafId !== null) {
      window.cancelAnimationFrame(this.rafId);
      this.rafId = null;
    }
    this.pending = [];
  }
  private scheduleRemeasure() {
    this.cancelRemeasure();
    const list = Array.from(this.turns);
    if (list.length === 0) return;
    const maxScroll = Math.max(1, this.scroller.scrollHeight - this.scroller.clientHeight);
    const ratio = Math.min(1, Math.max(0, this.scroller.scrollTop / maxScroll));
    const center = Math.round(ratio * (list.length - 1));
    // Order by distance from the current scroll position so visible turns re-measure on frame 1.
    const ordered: HTMLElement[] = [];
    for (let d = 0; ordered.length < list.length; d++) {
      if (d === 0) {
        if (list[center]) ordered.push(list[center]!);
      } else {
        if (center + d < list.length) ordered.push(list[center + d]!);
        if (center - d >= 0) ordered.push(list[center - d]!);
      }
    }
    this.pending = ordered;
    this.pump();
  }
  private pump = () => {
    this.rafId = null;
    let done = 0;
    while (this.pending.length > 0 && done < REMEASURE_BATCH) {
      const el = this.pending.shift()!;
      if (!this.turns.has(el)) continue;
      this.whole(el);
      this.measure.observe(el);
      done++;
    }
    if (this.pending.length > 0) {
      this.rafId = window.requestAnimationFrame(this.pump);
    }
  };
  private whole(el: HTMLElement) {
    el.style.contentVisibility = "";
    el.style.containIntrinsicBlockSize = "";
  }
}

/** Lets a finished turn be skipped while it is far away. Returns how to stop. */
export function restWhenFar(el: HTMLElement): (() => void) | undefined {
  const scroller = el.closest<HTMLElement>(".tm-room-scroll");
  if (!scroller) return;
  const room = rooms.get(scroller) ?? new Room(scroller);
  rooms.set(scroller, room);
  room.add(el);
  return () => room.drop(el);
}
