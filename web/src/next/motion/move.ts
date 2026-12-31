import { useLayoutEffect, useRef, type RefObject } from "react";
import { flushSync } from "react-dom";
import { curve, LIVELY, QUICK, SOFT, type Feel } from "./spring";

/** The person, or their system, asked for calm. Nobody sees a hidden page either. */
export const still = () =>
  typeof document === "undefined" || document.hidden || document.documentElement.dataset.motion === "reduced" ||
  matchMedia("(prefers-reduced-motion: reduce)").matches || typeof Element.prototype.animate !== "function";

const smooth = typeof CSS !== "undefined" && CSS.supports?.("transition-timing-function", "linear(0, 1)");
const curves = new Map<Feel, { easing: string; duration: number }>();
export function timing(feel: Feel): { easing: string; duration: number } {
  let made = curves.get(feel);
  if (!made) curves.set(feel, (made = smooth ? curve(feel) : { easing: "cubic-bezier(0.22, 1, 0.36, 1)", duration: 380 }));
  return made;
}

/**
 * Lets a thing that has jumped to its new place travel there. The way is added to whatever it is still doing, as on an
 * iPhone, so a second move in the middle of the first neither jumps nor stops.
 */
export function travel(el: Element, dx: number, dy: number, feel: Feel = SOFT, delay = 0) {
  if (still() || (Math.abs(dx) < 0.5 && Math.abs(dy) < 0.5)) return;
  el.animate([{ transform: `translate(${dx}px, ${dy}px)` }, { transform: "translate(0, 0)" }], { ...timing(feel), delay, fill: "backwards", composite: "add" });
}

export function rise(el: Element, dx: number, dy: number, delay = 0, feel: Feel = SOFT) {
  if (still()) return;
  travel(el, dx, dy, feel, delay);
  el.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 200, easing: "ease-out", delay, fill: "backwards" });
}

/** Where the person last pressed. What they opened comes out of there and goes back into it. */
let pressed = { x: 0, y: 0, at: -1e9 };
if (typeof window !== "undefined") {
  window.addEventListener("pointerdown", (e) => { pressed = { x: e.clientX, y: e.clientY, at: performance.now() }; }, { capture: true, passive: true });
}
export const lastPress = () => (performance.now() - pressed.at < 900 ? { x: pressed.x, y: pressed.y } : null);

/** Inside the app, so the styles and the theme still count for it. */
const holder = () => document.querySelector(".tm-shell, .cloud") ?? document.body;
const COLOURS = ["--bot-accent", "--bot-btn-bg", "--bot-btn-ink", "--bot-accent-ink", "--paper", "--sky-low", "--room-tint-strong"];

interface Place { left: number; top: number; width: number; height: number }

/** Something that only plays its way out: it holds nothing, answers to nobody, and stands above even a window. */
function lastLook(el: HTMLElement, at: Place, frames: Keyframe[], ms: number) {
  el.setAttribute("aria-hidden", "true");
  el.inert = true;
  Object.assign(el.style, {
    position: "fixed", inset: "auto", left: `${at.left}px`, top: `${at.top}px`, width: `${at.width}px`, height: `${at.height}px`, minWidth: "0", maxWidth: "none", maxHeight: "none",
    margin: "0", pointerEvents: "none", boxSizing: "border-box", animation: "none", transform: "none", zIndex: "90",
  });
  el.popover = "manual";
  holder().append(el);
  el.showPopover?.();
  el.animate(frames, { duration: ms, easing: "cubic-bezier(0.4, 0, 0.8, 0.6)", fill: "forwards" });
  // A timer, because an animation does not end while the page is hidden.
  window.setTimeout(() => el.remove(), ms);
}

/** Lets go of something React is taking away: a copy of it leaves, the real one is gone at once. */
export function leave(el: HTMLElement, at: Place, frames: Keyframe[], ms = 170) {
  const ghost = document.createElement("div");
  ghost.className = el.className;
  ghost.style.cssText = el.style.cssText;
  ghost.append(...(el.cloneNode(true) as HTMLElement).childNodes);
  const typed = el.querySelectorAll("textarea");
  ghost.querySelectorAll("textarea").forEach((t, i) => { t.value = typed[i]?.value ?? ""; });
  for (const n of ghost.querySelectorAll("[data-testid], [aria-live], [role]")) for (const a of ["data-testid", "aria-live", "role"]) n.removeAttribute(a);
  if (el.isConnected) {
    const look = getComputedStyle(el);
    for (const c of COLOURS) ghost.style.setProperty(c, look.getPropertyValue(c));
    Object.assign(ghost.style, { display: look.display, padding: look.padding, border: look.border, background: look.background, color: look.color, font: look.font, overflow: "hidden" });
  } else Object.assign(ghost.style, { padding: "0", border: "0", overflow: "visible" });
  lastLook(ghost, at, frames, ms);
}

/** Only a colour that goes: the dark behind a window, or a whole room shrinking back into a button. */
export function leaveColour(background: string, at: Place, frames: Keyframe[], ms: number) {
  const plain = document.createElement("div");
  Object.assign(plain.style, { background, border: "0", padding: "0" });
  lastLook(plain, at, frames, ms);
}
export const everywhere = () => ({ left: 0, top: 0, width: window.innerWidth, height: window.innerHeight });

/**
 * Stands inside a window, menu or list. It grows out of the button that asked for it, and shrinks back into it however
 * it is closed. It has to be inside, because only there does React say goodbye before the window is gone.
 */
export function Grow({ of, by = 0.35, small = 0.72, dim }: { of: RefObject<HTMLElement | null> | (() => HTMLElement | null); by?: number; small?: number; dim?: () => string }) {
  const how = useRef({ of, by, small, dim });
  useLayoutEffect(() => {
    const { of, by, small, dim } = how.current;
    let el: HTMLElement | null = null;
    let away: Keyframe = { opacity: 0 };
    let dark = "";
    // React hands the window over, and whoever opens it puts it in its place, later in this same commit. So look right
    // after that and before the paint.
    queueMicrotask(() => {
      el = typeof of === "function" ? of() : of.current;
      if (!el?.isConnected || still()) return;
      const from = lastPress();
      const box = el.getBoundingClientRect();
      const dx = from ? (from.x - box.left - box.width / 2) * by : 0;
      const dy = from ? (from.y - box.top - box.height / 2) * by : 12;
      const transform = `translate(${dx}px, ${dy}px) scale(${from ? small : 0.965})`;
      away = { transform, opacity: 0 };
      dark = dim?.() ?? "";
      el.animate([{ transform }, { transform: "none" }], timing(from ? SPRUNG : QUICK));
      el.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 130, easing: "ease-out" });
    });
    return () => {
      if (!el?.isConnected || still()) return;
      const at = el.getBoundingClientRect();
      if (!at.width) return;
      if (dark) leaveColour(dark, everywhere(), [{ opacity: 1 }, { opacity: 0 }], 190);
      leave(el, at, [{ transform: "none", opacity: 1 }, away]);
    };
  }, []);
  return null;
}
const SPRUNG: Feel = { damping: 0.82, response: 0.36 };

interface Shuffle {
  /** How the first rows, and later new ones, come in. `false` leaves the first ones where they are. */
  first?: boolean;
  from?: [dx: number, dy: number];
  /** How a row that is gone leaves. */
  out?: Keyframe;
  /** The list stands on its foot, so a row's place counts from there. */
  foot?: boolean;
  feel?: Feel;
}

/**
 * A list that is alive: rows come in one after the other, close the gap when one leaves, and make room for a new one.
 * One read of the layout for each change of the list (rows × changes, not rows × frames); between changes nothing runs.
 */
export function useShuffle(list: RefObject<HTMLElement | null>, key: string, how: Shuffle = {}) {
  const seen = useRef<Map<Element, Place> | null>(null);
  const now = useRef(how);
  now.current = how;
  useLayoutEffect(() => {
    const box = list.current;
    if (!box) return void (seen.current = null);
    const read = () => {
      const all = new Map<Element, Place>();
      const base = now.current.foot ? box.offsetHeight : 0;
      for (const row of box.children) {
        const { offsetLeft: left, offsetTop: top, offsetWidth: width, offsetHeight: height } = row as HTMLElement;
        all.set(row, { left, top: top - base, width, height });
      }
      return all;
    };
    const was = seen.current;
    const all = read();
    const { first = true, from = [0, 14], out, feel = SOFT } = now.current;
    let nth = 0;
    if (!still()) {
      for (const [row, at] of all) {
        const old = was?.get(row);
        if (old) travel(row, old.left - at.left, old.top - at.top, feel);
        else if ((was || first) && nth < 12) rise(row, from[0], from[1], was ? 0 : nth++ * 26, feel);
      }
      if (out && was) {
        const holder = box.getBoundingClientRect();
        const base = now.current.foot ? holder.height : 0;
        const inset = getComputedStyle(box).position === "static";
        for (const [row, at] of was) {
          if (all.has(row) || (row as HTMLElement).dataset.thrown) continue;
          // Places count from the box itself when it is positioned, and from its parent's frame when it is not.
          const x = inset ? at.left - box.offsetLeft : at.left;
          const y = inset ? at.top - box.offsetTop : at.top;
          leave(row as HTMLElement, { left: holder.left + x, top: holder.top + base + y, width: at.width, height: at.height }, [{ transform: "none", opacity: 1 }, out], 200);
        }
      }
    }
    seen.current = all;
    const size = new ResizeObserver(() => { seen.current = read(); });
    size.observe(box);
    return () => size.disconnect();
  }, [list, key]);
}

/** Which way the person went in the list of places: 1 is down, -1 is up. A page comes from where its row is. */
export const way = { dir: 1 };

/** The new bot's colour spreads through the air from the row that was pressed. One soft disc, scaled by the compositor. */
export function wave(air: HTMLElement, colour: string) {
  const from = lastPress();
  if (!from || still()) return;
  const drop = document.createElement("i");
  drop.className = "tm-wave";
  drop.style.background = `radial-gradient(closest-side, ${colour}, color-mix(in srgb, ${colour} 55%, transparent) 62%, transparent)`;
  drop.style.left = `${from.x}px`;
  drop.style.top = `${from.y}px`;
  air.append(drop);
  const big = (Math.hypot(window.innerWidth, window.innerHeight) * 2.2) / 320;
  drop.animate([{ transform: "scale(0.1)", opacity: 0.85 }, { opacity: 0.5, offset: 0.35 }, { transform: `scale(${big})`, opacity: 0 }], { duration: 900, easing: "cubic-bezier(0.16, 0.8, 0.3, 1)", fill: "forwards" });
  window.setTimeout(() => drop.remove(), 900);
}

/** Light or dark spreads over the whole window from the hand that asked for it. One picture of before, one of after. */
export function dayTurns(change: () => void) {
  const from = lastPress();
  const doc = document as Document & { startViewTransition?: (cb: () => void) => { ready: Promise<void>; finished: Promise<void> } };
  if (still() || !from || !doc.startViewTransition) return change();
  const root = document.documentElement;
  root.dataset.turning = "";
  let changed = false;
  const once = () => {
    if (changed) return;
    changed = true;
    flushSync(change);
  };
  const turn = doc.startViewTransition(once);
  const far = Math.hypot(Math.max(from.x, window.innerWidth - from.x), Math.max(from.y, window.innerHeight - from.y));
  const at = `at ${from.x}px ${from.y}px`;
  turn.ready.then(() => {
    root.animate({ clipPath: [`circle(0px ${at})`, `circle(${far}px ${at})`] }, { duration: 620, easing: "cubic-bezier(0.45, 0, 0.2, 1)", pseudoElement: "::view-transition-new(root)" });
  }, once);
  turn.finished.finally(() => { delete root.dataset.turning; }).catch(() => undefined);
}

/**
 * What was written leaves the box it was written in and becomes the message. The words fly on their own layer, because
 * the chat clips at its edge and the sent turn is replaced by the real one while they are still in the air.
 */
export function flySent(turn: HTMLElement, box: HTMLElement, column: HTMLElement, scroller: HTMLElement, sent: string) {
  if (still()) return;
  const at = turn.getBoundingClientRect();
  const start = box.getBoundingClientRect();
  const left = scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop;
  const top = at.top - left;
  // A message longer than the chat has nowhere to land in one piece.
  if (at.height > scroller.clientHeight * 0.6) return;
  const look = getComputedStyle(turn);
  const fly = document.createElement("div");
  fly.className = turn.className;
  fly.append(...(turn.cloneNode(true) as HTMLElement).childNodes);
  // A picture of the message, never a second message: whatever looks one up finds only the real one.
  for (const el of fly.querySelectorAll(".tm-user-text")) el.className = "tm-flying-text";
  for (const el of fly.querySelectorAll("[data-testid], [id]")) { el.removeAttribute("data-testid"); el.removeAttribute("id"); }
  for (const c of COLOURS) fly.style.setProperty(c, look.getPropertyValue(c));
  Object.assign(fly.style, { position: "fixed", left: `${at.left}px`, top: `${top}px`, width: `${at.width}px`, margin: "0", zIndex: "30", pointerEvents: "none" });
  fly.setAttribute("aria-hidden", "true");
  fly.inert = true;
  holder().append(fly);
  column.dataset.flying = "";
  // Sideways and upwards settle in their own time, which bends the way like a real throw.
  travel(fly, start.left - at.left, 0, QUICK);
  travel(fly, 0, start.top - top, LIVELY);
  const land = timing(LIVELY).duration;
  window.clearTimeout(landing);
  landing = window.setTimeout(() => {
    // The answer may have pushed the message up meanwhile. It goes the rest of the way itself.
    const real = [...column.querySelectorAll(sent)].pop();
    const [was, is] = [fly.getBoundingClientRect(), real?.getBoundingClientRect()];
    delete column.dataset.flying;
    fly.remove();
    if (real && is && Math.abs(was.top - is.top) < 200) travel(real, 0, was.top - is.top, QUICK);
  }, land);
}
let landing = 0;

/**
 * One marker for a whole list, which flows from the old choice to the new one: it stretches along its way and pulls
 * itself together when it arrives. `key` changes with the choice and with anything that moves the rows.
 */
export function useMarker(box: RefObject<HTMLElement | null>, mark: RefObject<HTMLElement | null>, key: string) {
  useLayoutEffect(() => {
    const host = box.current;
    const el = mark.current;
    if (!host || !el) return;
    let at: { x: number; y: number; w: number; h: number } | null = el.dataset.at ? JSON.parse(el.dataset.at) : null;
    const place = (flow: boolean) => {
      const row = host.querySelector<HTMLElement>('[aria-current="page"]');
      const r = row?.getBoundingClientRect();
      if (!r?.width) { el.style.opacity = "0"; at = null; delete el.dataset.at; return; }
      const h = host.getBoundingClientRect();
      const now = { x: r.left - h.left - host.clientLeft, y: r.top - h.top - host.clientTop + host.scrollTop, w: r.width, h: r.height };
      // A row that is still on its way to a new place is measured where it will arrive.
      for (let part: HTMLElement | null = row; part && part !== host; part = part.parentElement) {
        const { transform } = getComputedStyle(part);
        if (transform === "none") continue;
        const { m41, m42 } = new DOMMatrixReadOnly(transform);
        now.x -= m41;
        now.y -= m42;
      }
      // A row scrolled out of its list takes the marker with it.
      const view = row!.parentElement!.getBoundingClientRect();
      el.style.opacity = r.bottom > view.top + 8 && r.top < view.bottom - 8 ? "1" : "0";
      el.style.width = `${now.w}px`;
      el.style.height = `${now.h}px`;
      el.style.transform = `translate(${now.x}px, ${now.y}px)`;
      const was = at;
      at = now;
      el.dataset.at = JSON.stringify(now);
      if (!flow || !was || still()) return;
      const far = Math.abs(was.y - now.y);
      if (far < 1) return;
      travel(el, was.x - now.x, was.y - now.y, LIVELY);
      const long = 1 + Math.min(0.55, far / 420);
      el.firstElementChild?.animate(
        [{ transform: `scale(1, ${was.h / now.h})` }, { transform: `scale(${1 - (long - 1) * 0.16}, ${long})`, offset: 0.22 }, { transform: "scale(1.012, 0.97)", offset: 0.62 }, { transform: "none" }],
        { duration: 460, easing: "ease-out" },
      );
    };
    place(true);
    const quiet = () => place(false);
    host.addEventListener("scroll", quiet, { capture: true, passive: true });
    const size = new ResizeObserver(quiet);
    size.observe(host);
    for (const part of host.children) if (part !== el) size.observe(part);
    const activeRow = host.querySelector<HTMLElement>('[aria-current="page"]');
    if (activeRow) size.observe(activeRow);
    return () => { host.removeEventListener("scroll", quiet, { capture: true }); size.disconnect(); };
  }, [box, mark, key]);
}
