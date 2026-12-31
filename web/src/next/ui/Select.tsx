import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { Grow } from "../motion/move";
import { Check, ChevronDown, Search } from "lucide-react";

export interface Choice {
  value: string;
  label: string;
  /** A short remark on the right, such as "Chat only". */
  note?: string;
}

/** A longer list than this gets a box to narrow it down. */
const LONG = 12;
const GAP = 6;
const EDGE = 10;

/** One choice from a list. The list floats above everything, dialogs included, and stays inside the window. */
export function Select({
  id,
  value,
  options,
  onChange,
  disabled,
  className = "",
  "aria-label": ariaLabel,
  "data-testid": testId,
}: {
  id?: string;
  value: string;
  options: Choice[];
  onChange: (value: string) => void;
  disabled?: boolean;
  className?: string;
  "aria-label"?: string;
  "data-testid"?: string;
}) {
  const listId = useId();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const btn = useRef<HTMLButtonElement>(null);
  const pop = useRef<HTMLDivElement>(null);
  const typed = useRef({ text: "", at: 0 });
  const picked = options.find((o) => o.value === value);
  const long = options.length > LONG;
  const shown = useMemo(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    return words.length ? options.filter((o) => words.every((w) => `${o.label} ${o.note ?? ""}`.toLowerCase().includes(w))) : options;
  }, [options, query]);

  const close = useCallback((focus = true) => {
    setOpen(false);
    setQuery("");
    if (focus) btn.current?.focus();
  }, []);
  const show = () => {
    setActive(Math.max(0, options.findIndex((o) => o.value === value)));
    setOpen(true);
  };
  const choose = (choice: Choice | undefined) => {
    if (!choice) return;
    close();
    if (choice.value !== value) onChange(choice.value);
  };

  /** Beside its button. False when the button is out of sight. */
  const place = useCallback(() => {
    const list = pop.current;
    const anchor = btn.current?.getBoundingClientRect();
    if (!list || !anchor || anchor.bottom < 0 || anchor.top > window.innerHeight) return false;
    list.style.minWidth = `${anchor.width}px`;
    const below = window.innerHeight - anchor.bottom - GAP - EDGE;
    const above = anchor.top - GAP - EDGE;
    const up = below < Math.min(280, list.scrollHeight) && above > below;
    list.style.maxHeight = `${Math.min(360, up ? above : below)}px`;
    list.dataset.side = up ? "top" : "bottom";
    list.style.bottom = up ? `${window.innerHeight - anchor.top + GAP}px` : "";
    list.style.top = up ? "" : `${anchor.bottom + GAP}px`;
    list.style.left = `${Math.max(EDGE, Math.min(anchor.left, window.innerWidth - list.offsetWidth - EDGE))}px`;
    return true;
  }, []);

  useLayoutEffect(() => {
    if (!open) return;
    pop.current?.showPopover?.();
    place();
    pop.current?.querySelector("input")?.focus();
  }, [open, place]);

  useEffect(() => {
    if (!open) return;
    const outside = (e: Event) => {
      const at = e.target as Node;
      if (!pop.current?.contains(at) && !btn.current?.contains(at)) close(false);
    };
    // The page may still be moving to bring the button into view when it is pressed. So the list goes along with it.
    const moved = (e: Event) => {
      if (!pop.current?.contains(e.target as Node) && !place()) close(false);
    };
    const away = () => close(false);
    window.addEventListener("pointerdown", outside, true);
    window.addEventListener("scroll", moved, { capture: true, passive: true });
    window.addEventListener("resize", away);
    window.addEventListener("blur", away);
    return () => {
      window.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("scroll", moved, true);
      window.removeEventListener("resize", away);
      window.removeEventListener("blur", away);
    };
  }, [open, close, place]);

  useEffect(() => {
    if (open) pop.current?.querySelector(`[data-at="${active}"]`)?.scrollIntoView({ block: "nearest" });
  }, [open, active, shown]);

  const onKeyDown = (e: KeyboardEvent) => {
    if (disabled) return;
    const inBox = (e.target as HTMLElement).tagName === "INPUT";
    const letter = e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey;
    if (!open) {
      if (["ArrowDown", "ArrowUp", "Enter", " "].includes(e.key)) {
        e.preventDefault();
        show();
      }
      return;
    }
    const last = shown.length - 1;
    const to: Record<string, number> = { ArrowDown: Math.min(last, active + 1), ArrowUp: Math.max(0, active - 1), PageDown: Math.min(last, active + 8), PageUp: Math.max(0, active - 8), ...(!inBox && { Home: 0, End: last }) };
    if (e.key in to) {
      e.preventDefault();
      setActive(to[e.key]!);
    } else if (e.key === "Enter" || (e.key === " " && !inBox)) {
      e.preventDefault();
      choose(shown[active]);
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      close();
    } else if (e.key === "Tab") close();
    else if (letter && !inBox) {
      const now = performance.now();
      const was = now - typed.current.at < 700 ? typed.current.text : "";
      typed.current = { text: was + e.key.toLowerCase(), at: now };
      const hit = shown.findIndex((o) => o.label.toLowerCase().startsWith(typed.current.text));
      if (hit >= 0) setActive(hit);
    }
  };

  return (
    <span className="tm-pick" onKeyDown={onKeyDown}>
      <button
        ref={btn}
        id={id}
        type="button"
        role="combobox"
        className={`tm-select ${className}`}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? listId : undefined}
        aria-activedescendant={open && !long ? `${listId}-${active}` : undefined}
        aria-label={ariaLabel}
        data-value={value}
        data-testid={testId}
        disabled={disabled}
        onClick={() => (open ? close() : show())}
      >
        <span className="tm-pick-value">{picked?.label ?? value}</span>
        <ChevronDown size={15} strokeWidth={1.9} aria-hidden />
      </button>
      {open && (
        // A label around this would press the button again, so clicks stop here.
        <div ref={pop} popover="manual" className="tm-pick-list" onClick={(e) => e.preventDefault()}>
          <Grow of={pop} by={0.12} small={0.86} />
          {long && (
            <div className="tm-pick-find">
              <Search size={14} strokeWidth={1.8} aria-hidden />
              <input
                type="text"
                value={query}
                aria-label="Find in list"
                aria-controls={listId}
                aria-activedescendant={`${listId}-${active}`}
                placeholder="Find…"
                onChange={(e) => {
                  setQuery(e.target.value);
                  setActive(0);
                }}
              />
            </div>
          )}
          <div className="tm-pick-items" id={listId} role="listbox" aria-label={ariaLabel ?? "Choices"}>
            {shown.map((o, i) => (
              <div
                key={o.value}
                id={`${listId}-${i}`}
                data-at={i}
                data-value={o.value}
                role="option"
                aria-selected={o.value === value}
                className={`tm-pick-item ${i === active ? "is-active" : ""}`}
                onPointerMove={() => i !== active && setActive(i)}
                onClick={() => choose(o)}
              >
                <Check size={15} strokeWidth={2.2} aria-hidden />
                <span className="tm-pick-label">{o.label}</span>
                {o.note && <span className="tm-pick-note">{o.note}</span>}
              </div>
            ))}
            {shown.length === 0 && <div className="tm-pick-none">Nothing matches “{query.trim()}”.</div>}
          </div>
        </div>
      )}
    </span>
  );
}
