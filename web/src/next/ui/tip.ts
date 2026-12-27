/**
 * The app's own hint bubble, for anything with `data-tip` (and `data-keys` for its shortcut).
 * One bubble for the whole page. The name for screen readers stays in `aria-label`.
 */
const WAIT_MS = 420;
/** Going from one button to the next shows the next hint at once. */
const WARM_MS = 350;

export function installTips(): () => void {
  const tip = document.createElement("div");
  tip.className = "tm-tip";
  tip.setAttribute("popover", "manual");
  tip.setAttribute("aria-hidden", "true");
  const text = document.createElement("span");
  const keys = document.createElement("kbd");
  tip.append(text, keys);
  document.body.append(tip);

  let on: HTMLElement | null = null;
  let timer = 0;
  let closedAt = -Infinity;
  let up = false;

  const hide = () => {
    window.clearTimeout(timer);
    on = null;
    if (!up) return;
    up = false;
    closedAt = performance.now();
    tip.hidePopover?.();
  };
  const show = () => {
    const says = on?.dataset.tip;
    if (!on?.isConnected || !says) return;
    text.textContent = says;
    keys.textContent = on.dataset.keys ?? "";
    keys.hidden = !on.dataset.keys;
    // Opened again each time, so it lies above a dialog that came later.
    if (up) tip.hidePopover?.();
    tip.classList.toggle("is-next", performance.now() - closedAt < WARM_MS);
    tip.showPopover?.();
    up = true;
    const a = on.getBoundingClientRect();
    const [w, h] = [tip.offsetWidth, tip.offsetHeight];
    const above = a.bottom + h + 14 > window.innerHeight;
    const x = Math.max(8, Math.min(a.left + a.width / 2 - w / 2, window.innerWidth - w - 8));
    tip.style.left = `${x}px`;
    tip.style.top = `${above ? a.top - h - 8 : a.bottom + 8}px`;
    tip.style.setProperty("--at", `${a.left + a.width / 2 - x}px`);
    tip.dataset.side = above ? "top" : "bottom";
  };
  const enter = (el: HTMLElement | null, wait: number) => {
    if (el === on) return;
    hide();
    on = el;
    if (el) timer = window.setTimeout(show, performance.now() - closedAt < WARM_MS ? 0 : wait);
  };

  const find = (e: Event) => (e.target instanceof Element ? e.target.closest<HTMLElement>("[data-tip]") : null);
  const over = (e: PointerEvent) => { if (e.pointerType !== "touch") enter(find(e), WAIT_MS); };
  const focus = (e: FocusEvent) => {
    const el = find(e);
    if (el?.matches(":focus-visible")) enter(el, WAIT_MS);
  };
  const press = () => {
    const was = on;
    hide();
    // The same button says nothing again until the pointer has left it.
    on = was;
  };
  const key = (e: KeyboardEvent) => { if (e.key !== "Tab") hide(); };

  document.addEventListener("pointerover", over, { passive: true });
  document.addEventListener("focusin", focus);
  document.addEventListener("focusout", hide);
  document.addEventListener("pointerdown", press, { passive: true, capture: true });
  document.addEventListener("keydown", key, { capture: true });
  document.addEventListener("scroll", hide, { passive: true, capture: true });
  document.documentElement.addEventListener("pointerleave", hide);
  return () => {
    hide();
    tip.remove();
    document.removeEventListener("pointerover", over);
    document.removeEventListener("focusin", focus);
    document.removeEventListener("focusout", hide);
    document.removeEventListener("pointerdown", press, { capture: true });
    document.removeEventListener("keydown", key, { capture: true });
    document.removeEventListener("scroll", hide, { capture: true });
    document.documentElement.removeEventListener("pointerleave", hide);
  };
}
