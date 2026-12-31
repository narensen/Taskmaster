import { useEffect, useLayoutEffect, useRef, type ReactNode } from "react";
import { Check } from "lucide-react";
import { Grow } from "../motion/move";

export interface MenuItem { label: string; danger?: boolean; /** Something that is on or off. */ on?: boolean; keys?: string; run: () => void }

/** A small list of things to do, where it was asked for. */
export function Menu({ at, title, items, onClose, children }: { at: { x: number; y: number }; title: string; items: MenuItem[]; onClose: () => void; children?: ReactNode }) {
  const box = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    el.showPopover?.();
    el.style.left = `${Math.max(10, Math.min(at.x, window.innerWidth - el.offsetWidth - 10))}px`;
    el.style.top = `${Math.max(10, Math.min(at.y, window.innerHeight - el.offsetHeight - 10))}px`;
    el.querySelector<HTMLElement>("input, button")?.focus();
  }, [at]);
  useEffect(() => {
    const outside = (e: Event) => { if (!box.current?.contains(e.target as Node)) onClose(); };
    window.addEventListener("pointerdown", outside, true);
    window.addEventListener("blur", onClose);
    return () => { window.removeEventListener("pointerdown", outside, true); window.removeEventListener("blur", onClose); };
  }, [onClose]);
  return (
    <div
      ref={box} popover="manual" className="tm-menu-at" role="menu" aria-label={title}
      onKeyDown={(e) => {
        if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); return onClose(); }
        if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
        e.preventDefault();
        const all = [...box.current!.querySelectorAll<HTMLElement>("button")];
        const i = all.indexOf(document.activeElement as HTMLElement);
        all[(i + (e.key === "ArrowDown" ? 1 : -1) + all.length) % all.length]?.focus();
      }}
    >
      <Grow of={box} by={0.1} small={0.86} />
      {children}
      {items.map((item) => <button key={item.label} type="button" role={item.on === undefined ? "menuitem" : "menuitemcheckbox"} aria-checked={item.on} className={`tm-menu-item ${item.danger ? "is-danger" : ""}`} onClick={() => { onClose(); item.run(); }}>{item.label}{item.on && <Check size={14} strokeWidth={2.2} aria-hidden />}{item.keys && <kbd>{item.keys}</kbd>}</button>)}
    </div>
  );
}
