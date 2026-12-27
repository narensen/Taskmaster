/**
 * The browser skips turns that are out of view, and needs to know how tall they are. A guess moves the
 * text under a scrolling hand, so each finished turn is measured once, whole, and only then may be skipped.
 *
 * One observer per conversation, one answer per turn, and again for all when the width changes.
 */
const rooms = new WeakMap<Element, Room>();

class Room {
  private readonly turns = new Set<HTMLElement>();
  private readonly scroller: HTMLElement;
  private width = 0;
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
  private readonly size = new ResizeObserver(() => {
    const was = this.width;
    this.width = this.scroller.clientWidth;
    if (!was || was === this.width) return;
    // Text wraps differently now.
    for (const el of this.turns) {
      this.whole(el);
      this.measure.observe(el);
    }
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
    this.measure.disconnect();
    this.size.disconnect();
    rooms.delete(this.scroller);
  }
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
