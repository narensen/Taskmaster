import { lazy, memo, Suspense, useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { Bell, CalendarClock, History, Plus, Search, Settings, X } from "lucide-react";
import type { Bot } from "../api";
import { typing } from "../keys";
import { MOD } from "../desktop";
import { NeedsView } from "./needs/NeedsView";
import { NewBotInline } from "./NewBotInline";
import { PromisesView } from "./promises/PromisesView";
import { BotMenuHost } from "./room/BotMenu";
import { RoomView } from "./room/RoomView";
import { SettingsView } from "./settings/SettingsView";
import { useAppearance } from "./store/appearance";
import { store, useStore } from "./store/clientStore";
import { botPalette, formatElapsed } from "./store/humanize";
import { go, useNextLocation } from "./store/router";
import {
  DEFAULT_BOT_ID,
  selectActivePromisesCount,
  selectBotRailStatus,
  selectNeedsCount,
} from "./store/selectors";
import { LivingMark } from "./ui/LivingMark";
import { botMenuFrom } from "./ui/botMenuAt";
import { CrashGuard } from "./ui/CrashGuard";
import { Palette } from "./ui/Palette";
import { skyFor } from "./world/sky";
import "./shell.css";

const HistoryPage = lazy(() => import("./everyday/HistoryPage").then((m) => ({ default: m.HistoryPage })));

/** Shared 1 s clock active only while visible and at least one working bot is shown in the rail. */
const clockListeners = new Set<() => void>();
let clockTimer: number | null = null;
let clockVisBound = false;
let clockSec = Math.floor(Date.now() / 1000);

function tickClock() {
  clockSec = Math.floor(Date.now() / 1000);
  for (const listener of clockListeners) listener();
}

function syncClockTimer() {
  const hidden = typeof document !== "undefined" && document.hidden;
  if (clockListeners.size === 0 || hidden) {
    if (clockTimer !== null) {
      window.clearInterval(clockTimer);
      clockTimer = null;
    }
    return;
  }
  tickClock();
  if (clockTimer === null) {
    clockTimer = window.setInterval(tickClock, 1000);
  }
}

function subscribeClock(cb: () => void) {
  const wasEmpty = clockListeners.size === 0;
  clockListeners.add(cb);
  if (wasEmpty) {
    if (!clockVisBound && typeof document !== "undefined") {
      document.addEventListener("visibilitychange", syncClockTimer);
      clockVisBound = true;
    }
    syncClockTimer();
  }
  return () => {
    clockListeners.delete(cb);
    if (clockListeners.size === 0) {
      if (clockTimer !== null) {
        window.clearInterval(clockTimer);
        clockTimer = null;
      }
      if (clockVisBound && typeof document !== "undefined") {
        document.removeEventListener("visibilitychange", syncClockTimer);
        clockVisBound = false;
      }
    }
  };
}

function getClockSec() {
  return clockSec;
}

const WorkingElapsed = memo(function WorkingElapsed({ startedAt }: { startedAt: number }) {
  const nowSec = useSyncExternalStore(subscribeClock, getClockSec);
  return <>Working for {formatElapsed(nowSec - startedAt)}</>;
});

const RailBotRow = memo(function RailBotRow({
  bot,
  isCurrent,
  onOpen,
}: {
  bot: Bot;
  isCurrent: boolean;
  onOpen: (id: string) => void;
}) {
  const selectStatus = useCallback((s: Parameters<typeof selectBotRailStatus>[0]) => selectBotRailStatus(s, bot.id), [bot.id]);
  const status = useStore(selectStatus);
  const pal = botPalette(bot);

  return (
    <button
      type="button"
      className={`tm-rail-bot ${isCurrent ? "is-current" : ""}`}
      style={isCurrent ? ({ "--rail-bot-accent": pal.accent } as React.CSSProperties) : undefined}
      aria-current={isCurrent ? "page" : undefined}
      onClick={() => onOpen(bot.id)}
      onContextMenu={(e) => botMenuFrom(bot.id, e)}
      data-testid={`rail-bot-${bot.id}`}
    >
      <LivingMark bot={bot} state={status.state} />
      <span className="tm-rail-bot-copy">
        <span className="tm-rail-bot-name">{bot.name}</span>
        <span className="tm-rail-bot-state tm-tabular">
          {status.runningStartedAt !== null ? <WorkingElapsed startedAt={status.runningStartedAt} /> : status.line}
        </span>
      </span>
    </button>
  );
});

const Rail = memo(function Rail({
  activeBotId,
  activeView,
  addingBot,
  newBotBtnRef,
  onToggleAddBot,
  onOpenPalette,
  onPick,
}: {
  activeBotId: string | null;
  activeView: "room" | "needs" | "promises" | "history" | "settings";
  addingBot: boolean;
  newBotBtnRef: React.RefObject<HTMLButtonElement | null>;
  onToggleAddBot: (next: boolean) => void;
  onOpenPalette: () => void;
  onPick: () => void;
}) {
  const bots = useStore((s) => s.bots);
  const needsCount = useStore(selectNeedsCount);
  const activePromises = useStore(selectActivePromisesCount);

  const openBot = useCallback(
    (id: string) => {
      onPick();
      go(id === DEFAULT_BOT_ID ? "/" : `/bot/${encodeURIComponent(id)}`);
    },
    [onPick],
  );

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
            aria-label="Find anything"
            data-tip="Find anything"
            data-keys={`${MOD} K`}
            onClick={onOpenPalette}
            data-testid="rail-palette-btn"
          >
            <Search size={15} strokeWidth={1.7} aria-hidden />
          </button>
          <button
            ref={newBotBtnRef}
            type="button"
            className="tm-icon-btn"
            aria-label="New bot"
            aria-expanded={addingBot}
            data-tip="New bot"
            onClick={() => onToggleAddBot(!addingBot)}
            data-testid="rail-new-bot-btn"
          >
            <Plus size={16} strokeWidth={1.8} aria-hidden />
          </button>
        </div>
      </div>

      {addingBot && (
        <NewBotInline
          onClose={() => {
            onToggleAddBot(false);
            requestAnimationFrame(() => newBotBtnRef.current?.focus());
          }}
          onCreated={() => {
            onToggleAddBot(false);
            onPick();
          }}
        />
      )}

      <nav className="tm-rail-bots" aria-label="Bots">
        {bots.map((bot) => (
          <RailBotRow
            key={bot.id}
            bot={bot}
            isCurrent={activeView === "room" && activeBotId === bot.id}
            onOpen={openBot}
          />
        ))}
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
          {needsCount > 0 && (
            <span className="tm-rail-count tm-tabular" data-testid="rail-needs-count">
              {needsCount}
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

        <button
          type="button"
          className={`tm-rail-link ${activeView === "history" ? "is-current" : ""}`}
          aria-current={activeView === "history" ? "page" : undefined}
          onClick={() => { onPick(); go("/history"); }}
          data-testid="rail-history"
        >
          <History size={15} strokeWidth={1.7} aria-hidden />
          <span className="tm-rail-link-label">History</span>
        </button>
      </nav>

      <div className="tm-rail-foot">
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
});

/** The air behind everything. Two layers and one fade, so only the compositor works. */
const SkyLayers = memo(function SkyLayers({ top, low }: { top: string; low: string }) {
  const [layers, setLayers] = useState([{ id: 0, top, low }]);
  const newest = layers[layers.length - 1]!;
  if (newest.top !== top || newest.low !== low) setLayers([newest, { id: newest.id + 1, top, low }]);
  return (
    <div className="tm-sky" aria-hidden>
      {layers.map((l, i) => (
        <div
          key={l.id}
          className={i > 0 ? "is-new" : ""}
          style={{ background: `linear-gradient(${l.top}, ${l.low} 78%)` }}
          onAnimationEnd={() => setLayers((all) => all.filter((x) => x.id >= l.id))}
        />
      ))}
    </div>
  );
});

export function Shell() {
  const appearance = useAppearance();
  const loc = useNextLocation();
  const defaultBotId = useStore((s) => s.defaultBotId);
  const error = useStore((s) => s.error);
  const reconnecting = useStore((s) => s.reconnecting);
  const notices = useStore((s) => s.notices);

  const [paletteOpen, setPaletteOpen] = useState(false);
  const [addingBot, setAddingBot] = useState(false);
  const [mobileListOpen, setMobileListOpen] = useState(false);
  const composerRef = useRef<HTMLTextAreaElement>(null);
  const newBotBtnRef = useRef<HTMLButtonElement>(null);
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
          requestAnimationFrame(() => newBotBtnRef.current?.focus());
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

  // Pages without a bot keep the air of the last room.
  const lastRoom = useRef(DEFAULT_BOT_ID);
  if (activeBotId) lastRoom.current = activeBotId;
  const airBot = useStore((s) => s.bots.find((b) => b.id === lastRoom.current) ?? null);
  const sky = skyFor(botPalette(airBot).accent, appearance.resolvedTheme);

  // The desktop's own shortcut, or the app's icon, asks to talk: with the bot of the last room.
  const [talkAsked, setTalkAsked] = useState(false);
  const talkTaken = useCallback(() => setTalkAsked(false), []);
  useEffect(() => {
    const ask = () => {
      const bot = lastRoom.current;
      const { pathname } = window.location;
      const to = bot === DEFAULT_BOT_ID ? "/" : `/bot/${encodeURIComponent(bot)}`;
      if (pathname !== to) go(to);
      setPaletteOpen(false);
      setTalkAsked(true);
    };
    const params = new URLSearchParams(window.location.search);
    if (params.has("talk")) {
      params.delete("talk");
      const rest = params.toString();
      window.history.replaceState(null, "", window.location.pathname + (rest ? `?${rest}` : ""));
      ask();
    }
    window.addEventListener("taskmaster:talk", ask);
    return () => window.removeEventListener("taskmaster:talk", ask);
  }, []);

  const openPalette = useCallback(() => setPaletteOpen(true), []);
  const closePalette = useCallback(() => setPaletteOpen(false), []);
  const pickFromRail = useCallback(() => setMobileListOpen(false), []);
  const openMobileList = useCallback(() => setMobileListOpen(true), []);
  const openNewBotFromPalette = useCallback(() => {
    setAddingBot(true);
    setMobileListOpen(true);
  }, []);

  return (
    <div
      className={`tm-shell ${mobileListOpen ? "is-mobile-list" : ""}`}
      style={{ "--sky-top": sky.top, "--sky-low": sky.low, "--paper": sky.paper } as React.CSSProperties}
      data-testid="next-shell"
    >
      <SkyLayers top={sky.top} low={sky.low} />
      <BotMenuHost />
      <Rail
        activeBotId={activeBotId}
        activeView={loc.view}
        addingBot={addingBot}
        newBotBtnRef={newBotBtnRef}
        onToggleAddBot={setAddingBot}
        onOpenPalette={openPalette}
        onPick={pickFromRail}
      />

      <main className="tm-stage" id="main-content">
        {reconnecting && (
          <div className="tm-reconnect-bar" role="status" aria-live="polite" data-testid="reconnecting-bar">
            Reconnecting…
          </div>
        )}

        {error && !reconnecting && (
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
              focusSeq={loc.focusSeq}
              talkAsked={talkAsked}
              onTalkTaken={talkTaken}
              focusPageId={loc.pageId}
              resolvedTheme={appearance.resolvedTheme}
              composerRef={composerRef}
              onMobileBack={openMobileList}
              onWindowStateChange={onWindowStateChange}
            />
          )}

          {loc.view === "needs" && (
            <NeedsView onMobileBack={openMobileList} />
          )}

          {loc.view === "promises" && (
            <PromisesView
              focusRoutineId={loc.focusRoutineId}
              onMobileBack={openMobileList}
            />
          )}

          {loc.view === "history" && (
            <Suspense fallback={<section className="tm-page" aria-busy="true" />}>
              <HistoryPage onMobileBack={openMobileList} />
            </Suspense>
          )}

          {loc.view === "settings" && (
            <SettingsView
              section={loc.section}
              onMobileBack={openMobileList}
            />
          )}
        </CrashGuard>
      </main>

      <Palette
        open={paletteOpen}
        botId={lastRoom.current}
        onClose={closePalette}
        onNewBot={openNewBotFromPalette}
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
