/** Keeps a growing conversation at its end, and lets go the moment the person moves up. */

const NEAR = 24;
/** A bigger gap than this is not a growing reply, so it is not worth gliding through. */
const FAR = 400;

export interface Follower {
  /** Go to the end and stay there. `now` skips the glide. */
  toEnd(now?: boolean): void;
  /** Stay where the person is, or where the page is about to take them. */
  release(): void;
  /** Turns went in above by this many pixels. The reader keeps their place, and has not moved. */
  shift(by: number): void;
  dispose(): void;
}

/** What one scroll event means for following. */
export function nextFollow(was: boolean, move: { up: boolean; down: boolean; left: number; byHand: boolean }): boolean {
  // Text that gets shorter moves the end up to the reader. That is not the person going up.
  if (move.up) return was && (!move.byHand || move.left <= 1);
  if (move.down && move.left <= NEAR) return true;
  return was;
}

/** One glide step towards the end: quick at first, never more than what is left, and never stuck. */
export function glide(left: number, dt: number): number {
  return Math.min(left, Math.max(0.5, left * (1 - Math.exp(-dt * 13))));
}

export function followEnd(scroller: HTMLElement, column: HTMLElement, still: () => boolean, onFollow?: (follows: boolean) => void): Follower {
  let follow = true;
  let last = scroller.scrollTop;
  let height = scroller.scrollHeight;
  let view = scroller.clientHeight;
  let touched = -Infinity;
  let held = false;
  let raf = 0;
  let at = 0;
  let before = 0;
  let settling = performance.now() + 700;

  const end = () => Math.max(0, height - view);
  const stop = () => {
    if (raf) cancelAnimationFrame(raf);
    raf = 0;
  };
  const jump = () => {
    stop();
    scroller.scrollTop = end();
  };
  // One write per frame, and no layout read: the heights come from the observer below.
  const step = (now: number) => {
    raf = 0;
    if (!follow) return;
    const dt = Math.min(0.05, (now - before) / 1000);
    before = now;
    const left = end() - at;
    if (left <= 0.5) return void (scroller.scrollTop = end());
    at += glide(left, dt);
    scroller.scrollTop = at;
    raf = requestAnimationFrame(step);
  };
  const go = () => {
    const left = end() - scroller.scrollTop;
    if (left <= 1 && left >= -1) return;
    if (left < 0 || left > FAR || still() || performance.now() < settling) return jump();
    if (raf) return;
    at = scroller.scrollTop;
    before = performance.now();
    raf = requestAnimationFrame(step);
  };
  const set = (next: boolean) => {
    if (next === follow) return;
    follow = next;
    onFollow?.(next);
  };
  const release = () => {
    set(false);
    stop();
  };

  const touch = () => { touched = performance.now(); };
  const wheel = (e: WheelEvent) => {
    touch();
    if (e.deltaY < 0 && !e.ctrlKey && scroller.scrollTop > 0) release();
  };
  const key = (e: KeyboardEvent) => {
    touch();
    if (["ArrowUp", "PageUp", "Home"].includes(e.key) && scroller.scrollTop > 0 && e.target === scroller) release();
  };
  const press = () => { held = true; touch(); };
  const lift = () => { if (held) { held = false; touch(); } };
  const scrolled = () => {
    const top = scroller.scrollTop;
    const byHand = held || performance.now() - touched < 1200;
    const next = nextFollow(follow, { up: top < last - 0.5, down: top > last + 0.5, left: end() - top, byHand });
    last = top;
    if (next === follow) return;
    if (next) set(true);
    else release();
  };
  const seen = new ResizeObserver(() => {
    const room = view;
    height = scroller.scrollHeight;
    view = scroller.clientHeight;
    if (!follow) return;
    // The message box took or gave a line: the text sits on it, so it moves with it.
    if (view !== room) jump();
    else go();
  });

  scroller.addEventListener("wheel", wheel, { passive: true });
  scroller.addEventListener("touchmove", touch, { passive: true });
  scroller.addEventListener("keydown", key);
  scroller.addEventListener("pointerdown", press, { passive: true });
  window.addEventListener("pointerup", lift, { passive: true });
  window.addEventListener("pointercancel", lift, { passive: true });
  scroller.addEventListener("scroll", scrolled, { passive: true });
  seen.observe(scroller);
  seen.observe(column);

  return {
    toEnd(now = false) {
      set(true);
      height = scroller.scrollHeight;
      view = scroller.clientHeight;
      if (now) {
        settling = performance.now() + 700;
        jump();
      } else go();
    },
    release,
    shift(by) {
      scroller.scrollTop += by;
      last = scroller.scrollTop;
      at += by;
      height = scroller.scrollHeight;
    },
    dispose() {
      stop();
      seen.disconnect();
      scroller.removeEventListener("wheel", wheel);
      scroller.removeEventListener("touchmove", touch);
      scroller.removeEventListener("keydown", key);
      scroller.removeEventListener("pointerdown", press);
      window.removeEventListener("pointerup", lift);
      window.removeEventListener("pointercancel", lift);
      scroller.removeEventListener("scroll", scrolled);
    },
  };
}
