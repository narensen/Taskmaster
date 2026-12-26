import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Bell, CalendarClock, Code2, Plus, Search, Settings, X } from "lucide-react";
import { typing } from "../keys";
import { MOD } from "../desktop";
import { NeedsView } from "./needs/NeedsView";
import { NewBotInline } from "./NewBotInline";
import { PromisesView } from "./promises/PromisesView";
import { RoomView } from "./room/RoomView";
import { SettingsView } from "./settings/SettingsView";
import { useAppearance } from "./store/appearance";
import { store, useStore } from "./store/clientStore";
import { botPalette } from "./store/humanize";
import { go, useNextLocation } from "./store/router";
import {
  DEFAULT_BOT_ID,
  indexRoutinesByBot,
  indexSessionsByBot,
  selectBotStatus,
  selectNeeds,
} from "./store/selectors";
import { BotMark } from "./ui/BotMark";
import { CrashGuard } from "./ui/CrashGuard";
import { Palette } from "./ui/Palette";
import "./shell.css";

function Rail({
  activeBotId,
  activeView,
  addingBot,
  onToggleAddBot,
  onOpenPalette,
  onPick,
}: {
  activeBotId: string | null;
  activeView: "room" | "needs" | "promises" | "settings";
  addingBot: boolean;
  onToggleAddBot: (next: boolean) => void;
  onOpenPalette: () => void;
  onPick: () => void;
}) {
  const bots = useStore((s) => s.bots);
  const sessions = useStore((s) => s.sessions);
  const details = useStore((s) => s.sessionDetails);
  const routines = useStore((s) => s.routines);
  const needs = useStore(selectNeeds);
  const [nowSec, setNowSec] = useState(() => Math.floor(Date.now() / 1000));

  const anyRunning = useMemo(
    () => sessions.some((s) => (details[s.id]?.status ?? s.status) === "running"),
    [sessions, details],
  );

  useEffect(() => {
    if (!anyRunning) return;
    const t = window.setInterval(() => setNowSec(Math.floor(Date.now() / 1000)), 1000);
    return () => window.clearInterval(t);
  }, [anyRunning]);

  const sessionsByBot = useMemo(() => indexSessionsByBot(sessions), [sessions]);
  const routinesByBot = useMemo(() => indexRoutinesByBot(routines), [routines]);
  const needsByBot = useMemo(() => {
    const map = new Map<string, typeof needs>();
    for (const n of needs) {
      const list = map.get(n.botId);
      if (list) list.push(n);
      else map.set(n.botId, [n]);
    }
    return map;
  }, [needs]);

  const activePromises = useMemo(
    () => routines.filter((r) => r.enabled && !r.watch?.backoff?.paused_reason).length,
    [routines],
  );

  const openBot = (id: string) => {
    onPick();
    go(id === DEFAULT_BOT_ID ? "/" : `/bot/${encodeURIComponent(id)}`);
  };

  return (
    <aside className="tm-rail" aria-label="Taskmaster navigation" data-testid="shell-rail">
      <div className="tm-rail-head">
        <button
          type="button"
          className="tm-brand"
          onClick={() => openBot(DEFAULT_BOT_ID)}
        >
          Taskmaster
        </button>
        <div className="tm-rail-head-actions">
          <button
            type="button"
            className="tm-icon-btn"
            aria-label="Jump to"
            title={`Jump to (${MOD}+K)`}
            onClick={onOpenPalette}
            data-testid="rail-palette-btn"
          >
            <Search size={15} strokeWidth={1.7} aria-hidden />
          </button>
          <button
            type="button"
            className="tm-icon-btn"
            aria-label="New bot"
            aria-expanded={addingBot}
            title="New bot"
            onClick={() => onToggleAddBot(!addingBot)}
            data-testid="rail-new-bot-btn"
          >
            <Plus size={16} strokeWidth={1.8} aria-hidden />
          </button>
        </div>
      </div>

      {addingBot && (
        <NewBotInline
          onClose={() => onToggleAddBot(false)}
          onCreated={() => {
            onToggleAddBot(false);
            onPick();
          }}
        />
      )}

      <nav className="tm-rail-bots" aria-label="Bots">
        {bots.map((bot) => {
          const botSessions = sessionsByBot.get(bot.id) ?? [];
          const botRoutines = routinesByBot.get(bot.id) ?? [];
          const botNeeds = needsByBot.get(bot.id) ?? [];
          const status = selectBotStatus(botSessions, botRoutines, botNeeds, nowSec, details);
          const isCurrent = activeView === "room" && activeBotId === bot.id;
          const pal = botPalette(bot);

          return (
            <button
              key={bot.id}
              type="button"
              className={`tm-rail-bot ${isCurrent ? "is-current" : ""}`}
              style={isCurrent ? ({ "--rail-bot-accent": pal.accent } as React.CSSProperties) : undefined}
              aria-current={isCurrent ? "page" : undefined}
              onClick={() => openBot(bot.id)}
              data-testid={`rail-bot-${bot.id}`}
            >
              <BotMark bot={bot} state={status.state} size={24} />
              <span className="tm-rail-bot-copy">
                <span className="tm-rail-bot-name">{bot.name}</span>
                <span className="tm-rail-bot-state tm-tabular">{status.line}</span>
              </span>
            </button>
          );
        })}
      </nav>

      <div className="tm-rail-divider" role="separator" />

      <nav className="tm-rail-links" aria-label="Activity">
        <button
          type="button"
          className={`tm-rail-link ${activeView === "needs" ? "is-current" : ""}`}
          aria-current={activeView === "needs" ? "page" : undefined}
          onClick={() => { onPick(); go("/needs"); }}
          data-testid="rail-needs"
        >
          <Bell size={15} strokeWidth={1.7} aria-hidden />
          <span className="tm-rail-link-label">Needs you</span>
          {needs.length > 0 && (
            <span className="tm-rail-count tm-tabular" data-testid="rail-needs-count">
              {needs.length}
            </span>
          )}
        </button>

        <button
          type="button"
          className={`tm-rail-link ${activeView === "promises" ? "is-current" : ""}`}
          aria-current={activeView === "promises" ? "page" : undefined}
          onClick={() => { onPick(); go("/promises"); }}
          data-testid="rail-promises"
        >
          <CalendarClock size={15} strokeWidth={1.7} aria-hidden />
          <span className="tm-rail-link-label">Promises</span>
          {activePromises > 0 && (
            <span className="tm-rail-count tm-tabular">{activePromises}</span>
          )}
        </button>
      </nav>

      <div className="tm-rail-foot">
        <a href="/runs" className="tm-rail-link" data-testid="rail-studio">
          <Code2 size={15} strokeWidth={1.7} aria-hidden />
          <span className="tm-rail-link-label">Studio</span>
        </a>
        <button
          type="button"
          className={`tm-rail-link ${activeView === "settings" ? "is-current" : ""}`}
          aria-current={activeView === "settings" ? "page" : undefined}
          onClick={() => { onPick(); go("/settings"); }}
          data-testid="rail-settings"
        >
          <Settings size={15} strokeWidth={1.7} aria-hidden />
          <span className="tm-rail-link-label">Settings</span>
        </button>
      </div>
    </aside>
  );
}

export function Shell() {
  const appearance = useAppearance();
  const loc = useNextLocation();
  const defaultBotId = useStore((s) => s.defaultBotId);
  const error = useStore((s) => s.error);
  const notices = useStore((s) => s.notices);

  const [paletteOpen, setPaletteOpen] = useState(false);
  const [addingBot, setAddingBot] = useState(false);
  const [mobileListOpen, setMobileListOpen] = useState(false);
  const composerRef = useRef<HTMLTextAreaElement>(null);
  const closeWindowRef = useRef<(() => void) | null>(null);

  const onWindowStateChange = useCallback((fn: (() => void) | null) => {
    closeWindowRef.current = fn;
  }, []);

  useEffect(() => {
    store.start();
    return () => store.stop();
  }, []);

  // Canonicalize legacy `/?bot=<id>` links into `/bot/<id>` without losing `?session=`.
  useEffect(() => {
    if (window.location.pathname === "/") {
      const params = new URLSearchParams(window.location.search);
      const qBot = params.get("bot")?.trim();
      if (qBot) {
        params.delete("bot");
        const qs = params.toString();
        const target =
          qBot === DEFAULT_BOT_ID
            ? (qs ? `/?${qs}` : "/")
            : `/bot/${encodeURIComponent(qBot)}${qs ? `?${qs}` : ""}`;
        go(target, true);
      }
    }
  }, [loc]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      if (mod && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPaletteOpen((v) => !v);
        return;
      }
      if (e.key === "Escape") {
        if (paletteOpen) {
          e.preventDefault();
          setPaletteOpen(false);
          return;
        }
        if (addingBot) {
          e.preventDefault();
          setAddingBot(false);
          return;
        }
        if (closeWindowRef.current) {
          e.preventDefault();
          closeWindowRef.current();
          return;
        }
      }
      if (!mod && !e.altKey && e.key === "/" && !typing(e.target)) {
        if (composerRef.current) {
          e.preventDefault();
          composerRef.current.focus();
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [paletteOpen, addingBot]);

  const activeBotId = loc.view === "room" ? (loc.botId || defaultBotId || DEFAULT_BOT_ID) : null;

  useEffect(() => {
    store.setVisibleRoomBot(activeBotId);
  }, [activeBotId]);

  return (
    <div
      className={`tm-shell ${mobileListOpen ? "is-mobile-list" : ""}`}
      data-testid="next-shell"
    >
      <Rail
        activeBotId={activeBotId}
        activeView={loc.view}
        addingBot={addingBot}
        onToggleAddBot={setAddingBot}
        onOpenPalette={() => setPaletteOpen(true)}
        onPick={() => setMobileListOpen(false)}
      />

      <main className="tm-stage" id="main-content">
        {error && (
          <div className="tm-banner-error" role="alert">
            <span>{error}</span>
            <button type="button" className="tm-btn-text" onClick={() => void store.bootstrap()}>
              Retry
            </button>
          </div>
        )}

        <CrashGuard place={`${loc.view}/${activeBotId ?? ""}/${loc.view === "settings" ? loc.section ?? "" : ""}`}>
          {loc.view === "room" && activeBotId && (
            <RoomView
              botId={activeBotId}
              focusSessionId={loc.sessionId}
              focusPageId={loc.pageId}
              resolvedTheme={appearance.resolvedTheme}
              composerRef={composerRef}
              onMobileBack={() => setMobileListOpen(true)}
              onWindowStateChange={onWindowStateChange}
            />
          )}

          {loc.view === "needs" && (
            <NeedsView onMobileBack={() => setMobileListOpen(true)} />
          )}

          {loc.view === "promises" && (
            <PromisesView
              focusRoutineId={loc.focusRoutineId}
              onMobileBack={() => setMobileListOpen(true)}
            />
          )}

          {loc.view === "settings" && (
            <SettingsView
              section={loc.section}
              onMobileBack={() => setMobileListOpen(true)}
            />
          )}
        </CrashGuard>
      </main>

      <Palette
        open={paletteOpen}
        onClose={() => setPaletteOpen(false)}
        onNewBot={() => {
          setAddingBot(true);
          setMobileListOpen(true);
        }}
      />

      {notices.length > 0 && (
        <div className="tm-notices" role="status" aria-live="polite">
          {notices.map((n) => (
            <div key={n.id} className={`tm-toast ${n.tone === "error" ? "is-error" : ""}`}>
              <span>{n.text}</span>
              <button
                type="button"
                className="tm-icon-btn"
                aria-label="Dismiss notice"
                onClick={() => store.dismissNotice(n.id)}
              >
                <X size={13} aria-hidden />
              </button>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
