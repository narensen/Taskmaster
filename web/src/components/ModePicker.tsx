// Who does the work, picked via a compact borderless dropdown in the composer:
// Taskmaster's model-driven Auto, Direct Agent, or orchestrated Swarm (plus Review on settled runs).

import * as Popover from "@radix-ui/react-popover";
import { useCallback, useEffect, useState } from "react";
import { Bot, Check, ChevronDown, Network, ScanSearch, Wand2 } from "lucide-react";
import type { RunMode } from "../api";
import { setPrefs, usePrefs } from "../prefs";

export const MODES: { id: RunMode; label: string; short: string; icon: typeof Bot; title: string }[] = [
  {
    id: "auto",
    label: "Auto",
    short: "Model plans & picks parallelism",
    icon: Wand2,
    title: "Auto: model deliberates and executes directly, launching parallel workers only when volume warrants it.",
  },
  {
    id: "agent",
    label: "Agent",
    short: "Single interactive agent",
    icon: Bot,
    title: "Direct Agent: one interactive agent starts immediately (no plan gate) in Local or Worktree checkout.",
  },
  {
    id: "code",
    label: "Swarm",
    short: "Master + parallel isolated workers",
    icon: Network,
    title: "Swarm (Orchestrator): master deliberates contracts up front and parallel isolated-worktree workers build and verify together.",
  },
];

/** On a finished run the picker also offers Review: one reviewer reads the run's changes. */
export type PickMode = RunMode | "review";

const REVIEW = {
  id: "review" as const,
  label: "Review",
  short: "Read-only change review",
  icon: ScanSearch,
  title: "Review: one reviewer reads this run's changes and a second checks what it reports. Nothing is modified.",
};

/** The composer's mode, remembered across runs and reloads. */
export function useRunMode(): [RunMode, (mode: RunMode) => void] {
  const mode = usePrefs().runMode ?? "auto";
  const set = useCallback((next: RunMode) => setPrefs({ runMode: next }), []);
  return [mode, set];
}

export function ModePicker<M extends PickMode = RunMode>({
  value,
  onChange,
  label = "Mode",
  review = false,
  side = "bottom",
  align = "start",
}: {
  value: M;
  onChange: (mode: M) => void;
  label?: string;
  /** Offer Review too. */
  review?: boolean;
  side?: "top" | "bottom";
  align?: "start" | "end";
}) {
  const [open, setOpen] = useState(false);
  useEffect(() => {
    if (!open) return;
    const close = () => setOpen(false);
    window.addEventListener("resize", close);
    return () => window.removeEventListener("resize", close);
  }, [open]);

  const modes = (review ? [...MODES, REVIEW] : MODES) as {
    id: M;
    label: string;
    short: string;
    icon: typeof Bot;
    title: string;
  }[];
  const current = modes.find((m) => m.id === value) ?? modes[0]!;
  const CurrentIcon = current.icon;

  return (
    <Popover.Root open={open} onOpenChange={setOpen} modal={false}>
      <Popover.Trigger asChild>
        <button
          type="button"
          className={`model-pill mode-dropdown-trigger ${open ? "on" : ""}`}
          aria-label={`${label}: ${current.label}`}
          aria-haspopup="menu"
          aria-expanded={open}
          data-mode={current.id}
          data-testid="mode-picker"
          title={current.title}
        >
          <CurrentIcon size={13} strokeWidth={1.85} aria-hidden />
          <span className="mode-trigger-label">{current.label}</span>
          <ChevronDown size={11} className="prov-chev" aria-hidden />
        </button>
      </Popover.Trigger>
      {open && (
        <Popover.Portal>
          <Popover.Content
            asChild
            side={side}
            sideOffset={6}
            align={align}
            collisionPadding={12}
            sticky="always"
            hideWhenDetached
          >
            <div className="pop mode-menu" role="menu" aria-label={label} data-testid="mode-menu">
              {modes.map((m) => {
                const on = m.id === value;
                const Icon = m.icon;
                return (
                  <button
                    key={m.id}
                    type="button"
                    role="menuitemradio"
                    aria-checked={on}
                    data-mode={m.id}
                    data-testid={`mode-${m.id}`}
                    className={`pop-item mode-menu-item ${on ? "on" : ""}`}
                    title={m.title}
                    onClick={() => {
                      onChange(m.id);
                      setOpen(false);
                    }}
                  >
                    <Icon size={14} strokeWidth={1.85} className="mode-menu-ico" aria-hidden />
                    <span className="mode-menu-copy">
                      <span className="mode-menu-name">{m.label}</span>
                      <span className="mode-menu-desc">{m.short}</span>
                    </span>
                    {on && <Check size={13} className="mode-menu-check" aria-hidden />}
                  </button>
                );
              })}
            </div>
          </Popover.Content>
        </Popover.Portal>
      )}
    </Popover.Root>
  );
}
