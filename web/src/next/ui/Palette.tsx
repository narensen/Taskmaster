import { useEffect, useMemo, useRef, useState } from "react";
import { Bell, CalendarClock, Code2, Plus, Search, Settings, SunMoon } from "lucide-react";
import { useStore } from "../store/clientStore";
import { go } from "../store/router";
import { DEFAULT_BOT_ID, selectNeeds } from "../store/selectors";
import { getNextThemePref, setNextThemePref } from "../store/appearance";
import { BotMark } from "./BotMark";

interface PaletteItem {
  id: string;
  label: string;
  hint?: string;
  keywords: string;
  icon: React.ReactNode;
  run: () => void;
}

export function Palette({
  open,
  onClose,
  onNewBot,
}: {
  open: boolean;
  onClose: () => void;
  onNewBot: () => void;
}) {
  if (!open) return null;
  return <PaletteDialog onClose={onClose} onNewBot={onNewBot} />;
}

function PaletteDialog({
  onClose,
  onNewBot,
}: {
  onClose: () => void;
  onNewBot: () => void;
}) {
  const bots = useStore((s) => s.bots);
  const needsCount = useStore((s) => selectNeeds(s).length);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    const raf = requestAnimationFrame(() => inputRef.current?.focus());
    return () => cancelAnimationFrame(raf);
  }, []);

  const items = useMemo<PaletteItem[]>(() => {
    const botItems: PaletteItem[] = bots.map((b) => ({
      id: `bot:${b.id}`,
      label: b.name,
      hint: b.tagline || "Room",
      keywords: `${b.name} ${b.tagline} ${b.description}`.toLowerCase(),
      icon: <BotMark bot={b} size={18} />,
      run: () => {
        onClose();
        go(b.id === DEFAULT_BOT_ID ? "/" : `/bot/${encodeURIComponent(b.id)}`);
      },
    }));

    const navItems: PaletteItem[] = [
      {
        id: "nav:needs",
        label: "Needs you",
        hint: needsCount > 0 ? `${needsCount} waiting` : "Open asks",
        keywords: "needs inbox asks waiting handoffs approvals",
        icon: <Bell size={15} strokeWidth={1.7} aria-hidden />,
        run: () => { onClose(); go("/needs"); },
      },
      {
        id: "nav:promises",
        label: "Promises",
        hint: "Follow-ups, routines and watches",
        keywords: "promises routines schedules watches follow-ups",
        icon: <CalendarClock size={15} strokeWidth={1.7} aria-hidden />,
        run: () => { onClose(); go("/promises"); },
      },
      {
        id: "nav:settings",
        label: "Settings",
        hint: "Appearance, engines, connections, devices",
        keywords: "settings preferences appearance theme voice memory engines",
        icon: <Settings size={15} strokeWidth={1.7} aria-hidden />,
        run: () => { onClose(); go("/settings"); },
      },
      {
        id: "nav:studio",
        label: "Studio",
        hint: "Coding runs, reviews and files",
        keywords: "studio coding runs reviews files swarm knowledge",
        icon: <Code2 size={15} strokeWidth={1.7} aria-hidden />,
        run: () => { onClose(); go("/runs"); },
      },
      {
        id: "act:new-bot",
        label: "New bot",
        hint: "Create a teammate in the rail",
        keywords: "new create add bot teammate",
        icon: <Plus size={15} strokeWidth={1.7} aria-hidden />,
        run: () => { onClose(); onNewBot(); },
      },
      {
        id: "act:theme",
        label: "Cycle appearance",
        hint: "System, light or dark",
        keywords: "theme dark light system appearance mode",
        icon: <SunMoon size={15} strokeWidth={1.7} aria-hidden />,
        run: () => {
          const cur = getNextThemePref();
          setNextThemePref(cur === "system" ? "light" : cur === "light" ? "dark" : "system");
          onClose();
        },
      },
    ];

    const all = [...botItems, ...navItems];
    const q = query.trim().toLowerCase();
    if (!q) return all;
    return all.filter((item) => item.label.toLowerCase().includes(q) || item.keywords.includes(q));
  }, [bots, needsCount, query, onClose, onNewBot]);

  useEffect(() => {
    setActive(0);
  }, [query]);

  return (
    <div
      className="tm-palette-backdrop"
      role="presentation"
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="tm-palette" role="dialog" aria-modal="true" aria-label="Jump to">
        <div className="tm-palette-head">
          <Search size={15} strokeWidth={1.7} aria-hidden />
          <input
            ref={inputRef}
            role="combobox"
            aria-expanded="true"
            aria-controls="tm-palette-list"
            aria-activedescendant={items[active] ? `tm-palette-opt-${items[active]!.id}` : undefined}
            aria-label="Jump to a bot or page"
            placeholder="Jump to a bot, Needs you, Promises, Settings, Studio…"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                onClose();
              } else if (e.key === "ArrowDown") {
                e.preventDefault();
                setActive((i) => (items.length ? (i + 1) % items.length : 0));
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                setActive((i) => (items.length ? (i - 1 + items.length) % items.length : 0));
              } else if (e.key === "Enter") {
                e.preventDefault();
                items[active]?.run();
              }
            }}
          />
          <kbd className="tm-kbd">Esc</kbd>
        </div>
        <div className="tm-palette-list" id="tm-palette-list" role="listbox">
          {items.length === 0 ? (
            <div className="tm-palette-empty">Nothing matches “{query}”.</div>
          ) : (
            items.map((item, idx) => (
              <button
                key={item.id}
                id={`tm-palette-opt-${item.id}`}
                type="button"
                role="option"
                aria-selected={idx === active}
                className={`tm-palette-item ${idx === active ? "is-active" : ""}`}
                onMouseEnter={() => setActive(idx)}
                onClick={item.run}
              >
                <span className="tm-palette-ico">{item.icon}</span>
                <span className="tm-palette-label">{item.label}</span>
                {item.hint && <span className="tm-palette-hint">{item.hint}</span>}
              </button>
            ))
          )}
        </div>
      </div>
    </div>
  );
}
