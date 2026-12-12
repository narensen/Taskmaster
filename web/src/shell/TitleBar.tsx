// The top of the window: the path to where you are on the left, actions and the window's
// own controls on the right, on the same surface as the app below it. The bar is the
// window's drag area in the desktop app.

import { Suspense, lazy, useEffect, useState, type ReactNode } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import { Ellipsis, ChevronsUpDown, Columns2, Minus, Moon, Square, Copy, Sun, SquareTerminal, X, PanelLeft } from "lucide-react";
import { Link } from "../router";
import { MOD, isDesktop, isMac, ownTitleBar, windowControls } from "../desktop";
import { Tip } from "../components/Tip";
import { NotificationsButton } from "../components/NotificationsControl";
import { ServerButton } from "../components/ServerControl";
import { UsageButton } from "../components/UsageControl";
import { setPrefs, usePrefs } from "../prefs";

const GitChipLazy = lazy(() => import("./GitChip").then((m) => ({ default: m.GitChip })));

export interface Crumb {
  label: string;
  to?: string;
}

function Controls() {
  const [max, setMax] = useState(false);
  useEffect(() => {
    void windowControls.isMaximized().then(setMax);
    let stop: (() => void) | null = null;
    void windowControls.onResized(() => void windowControls.isMaximized().then(setMax)).then((s) => (stop = s));
    return () => stop?.();
  }, []);
  return (
    <div className="win-controls" role="group" aria-label="Window">
      <button type="button" className="win-btn" aria-label="Minimize" onClick={windowControls.minimize}>
        <Minus size={11} strokeWidth={1.75} />
      </button>
      <button type="button" className="win-btn" aria-label={max ? "Restore" : "Maximize"} onClick={windowControls.toggleMaximize}>
        {max ? <Copy size={10} strokeWidth={1.75} style={{ transform: "scaleX(-1)" }} /> : <Square size={10} strokeWidth={1.75} />}
      </button>
      <button type="button" className="win-btn close" aria-label="Close" onClick={windowControls.close}>
        <X size={11} strokeWidth={1.75} />
      </button>
    </div>
  );
}

export function TitleBar({
  crumbs,
  onPalette,
  onTerminal,
  onMenu,
  narrow,
  menuOpen,
  terminalOpen,
  splitOpen = false,
  onToggleSplit,
  showGit = true,
  extra,
}: {
  crumbs: Crumb[];
  onPalette?: () => void;
  onTerminal: () => void;
  onMenu: () => void;
  narrow: boolean;
  menuOpen: boolean;
  terminalOpen: boolean;
  splitOpen?: boolean;
  onToggleSplit?: () => void;
  showGit?: boolean;
  extra?: ReactNode;
}) {
  const p = usePrefs();
  const [tools, setTools] = useState<"server" | "menu" | null>(null);
  useEffect(() => {
    if (!narrow) { setTools(null); return; }
    const show = () => setTools("server");
    window.addEventListener("taskmaster-open-server", show);
    return () => window.removeEventListener("taskmaster-open-server", show);
  }, [narrow]);
  const project = (
    <>
      {showGit && (
        <Suspense fallback={null}>
          <GitChipLazy />
        </Suspense>
      )}
      {showGit && onPalette && (
        <Tip label="Switch project or search" keys={`${MOD} K`}>
          <button
            type="button"
            className="tb-btn tb-switch-proj"
            aria-label="Switch project"
            data-testid="switch-project-btn"
            onClick={() => { setTools(null); onPalette(); }}
          >
            <ChevronsUpDown size={13} strokeWidth={1.75} aria-hidden />
          </button>
        </Tip>
      )}
    </>
  );
  const actions = (
    <>
        {extra}
        <ServerButton startOpen={tools === "server"} />
        <UsageButton placement="top" showLabel />
        {onToggleSplit && (
          <Tip label={splitOpen ? "Close split pane" : "Split workspace pane"} keys={`${MOD} ⇧ \\`}>
            <button
              type="button"
              className={`tb-btn ${splitOpen ? "on" : ""}`}
              data-testid="split-pane-btn"
              aria-label={splitOpen ? "Close split pane" : "Split workspace pane"}
              aria-pressed={splitOpen}
              onClick={onToggleSplit}
            >
              <Columns2 size={14} strokeWidth={1.75} />
            </button>
          </Tip>
        )}
        <Tip label="Terminal" keys={`${MOD} J`}>
          <button type="button" className={`tb-btn ${terminalOpen ? "on" : ""}`} aria-label="Terminal" aria-pressed={terminalOpen} onClick={() => { setTools(null); onTerminal(); }}>
            <SquareTerminal size={14} strokeWidth={1.75} />
          </button>
        </Tip>
        <Tip label={p.theme === "dark" ? "Light theme" : "Dark theme"}>
          <button type="button" className="tb-btn" aria-label="Toggle theme" onClick={() => setPrefs({ theme: p.theme === "dark" ? "light" : "dark" })}>
            {p.theme === "dark" ? <Sun size={14} strokeWidth={1.75} /> : <Moon size={14} strokeWidth={1.75} />}
          </button>
        </Tip>
    </>
  );
  const drag = isDesktop() ? { "data-tauri-drag-region": true } : {};
  return (
    <header inert={menuOpen} className={`titlebar ${isDesktop() && isMac ? "mac-lights" : ""}`} {...drag}>
      <button type="button" className="tb-btn tb-menu" aria-expanded={menuOpen} aria-label="Menu" onClick={onMenu}>
        <PanelLeft size={15} strokeWidth={1.75} />
      </button>
      <nav className="crumbs" aria-label="Where you are" {...drag}>
        <ol>
          {crumbs.map((c, i) => {
            const last = i === crumbs.length - 1;
            return (
              <li key={`${i}:${c.label}`} className={last ? "here" : "parent"}>
                {i > 0 && (
                  <span className="crumb-sep" aria-hidden>
                    /
                  </span>
                )}
                {c.to && !last ? (
                  <Link to={c.to} className="crumb clip">
                    {c.label}
                  </Link>
                ) : (
                  <span className="crumb clip" aria-current={last ? "page" : undefined}>
                    {c.label}
                  </span>
                )}
              </li>
            );
          })}
        </ol>
      </nav>
      {!narrow && project}
      <div className="tb-fill" {...drag} />
      <div className="tb-actions">
        <NotificationsButton />
        {narrow ? (
          <Dialog.Root modal={false} open={!!tools} onOpenChange={(open) => setTools(open ? "menu" : null)}>
            <Dialog.Trigger asChild>
              <button className="tb-btn" type="button" aria-label="Workspace tools"><Ellipsis size={20} /></button>
            </Dialog.Trigger>
            <Dialog.Portal>
              <Dialog.Content
                className="mobile-tools" aria-describedby={undefined}
                aria-label="Workspace tools" tabIndex={-1}
                onOpenAutoFocus={(event) => {
                  event.preventDefault();
                  (event.target as HTMLElement).focus();
                }}
              >
                <Dialog.Title className="sr-only">Workspace tools</Dialog.Title>
                {project}
                {actions}
              </Dialog.Content>
            </Dialog.Portal>
          </Dialog.Root>
        ) : actions}
      </div>
      {ownTitleBar() && <Controls />}
    </header>
  );
}
