import { lazy, memo, Suspense, useCallback, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { ArrowDownCircle, Bell, CalendarClock, Code2, History, Plus, Search, Settings, X } from "lucide-react";
import type { Bot } from "../api";
import { typing } from "../keys";
import { isDesktop, MOD } from "../desktop";
import { NeedsView } from "./needs/NeedsView";
import { NewBotInline } from "./NewBotInline";
import { PromisesView } from "./promises/PromisesView";
import { BotMenuHost } from "./room/BotMenu";
import { travel, useMarker, useShuffle, wave, way } from "./motion/move";
import { RoomView } from "./room/RoomView";
import { preloadSettingsPage, SettingsView } from "./settings/SettingsView";
import { useAppearance } from "./store/appearance";
import {
  appUpdate,
  selectAvailableVersion,
  selectCanInstallUpdate,
  useAppUpdate,
  type AppUpdateSnapshot,
} from "./store/appUpdate";
import {
  formatInstallProgress,
  shouldShowSettingsUpdateDot,
  shouldShowShellUpdateCard,
} from "./store/appUpdateLogic";
import { store, useStore } from "./store/clientStore";
import { botPalette, formatElapsed } from "./store/humanize";
import { go, useNextLocation } from "./store/router";
import {
  DEFAULT_BOT_ID,
  selectActivePromisesCount,
  selectBotMap,
  selectBotRailStatus,
  selectNeedsCount,
} from "./store/selectors";
import { LivingMark } from "./ui/LivingMark";
import { sizeText } from "./ui/files";
import { botMenuFrom } from "./ui/botMenuAt";
import { CrashGuard } from "./ui/CrashGuard";
import { Notices } from "./ui/Notices";
import { Palette } from "./ui/Palette";
import { skyFor } from "./world/sky";
import "./shell.css";

const loadHistoryPage = () => import("./everyday/HistoryPage");
const HistoryPage = lazy(() => loadHistoryPage().then((m) => ({ default: m.HistoryPage })));

// The coding threads bring their own styles and code, which nobody pays for before they go there.
const loadCodePage = () => import("./code/CodePage");
const CodePage = lazy(() => loadCodePage().then((m) => ({ default: m.CodePage })));

const preloadCode = () => {
  void loadCodePage();
};
const preloadNeeds = () => {
  void import("./needs/NeedsPage");
};
const preloadPromises = () => {
  void import("./promises/PromisesPage");
};
const preloadHistory = () => {
  void loadHistoryPage();
};
const preloadSettings = () => {
  preloadSettingsPage();
};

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

function selectShowRailUpdateCard(s: AppUpdateSnapshot): boolean {
  const desktop = isDesktop();
  return shouldShowShellUpdateCard({
    status: s.status,
    version: selectAvailableVersion(s),
    canInstall: selectCanInstallUpdate(s, desktop),
    dismissedVersion: s.dismissedVersion,
    doneDismissed: s.doneDismissed,
    installSource: s.installSource,
  });
}

function selectShowRailSettingsDot(s: AppUpdateSnapshot): boolean {
  const desktop = isDesktop();
  return shouldShowSettingsUpdateDot({
    status: s.status,
    version: selectAvailableVersion(s),
    canInstall: selectCanInstallUpdate(s, desktop),
    dismissedVersion: s.dismissedVersion,
  });
}

const RailUpdateCard = memo(function RailUpdateCard() {
  const desktop = isDesktop();
  const status = useAppUpdate((s) => s.status);
  const version = useAppUpdate(selectAvailableVersion);
  const desktopReady = useAppUpdate((s) => Boolean(s.desktopUpdate?.ready));
  const progress = useAppUpdate((s) => s.progress);
  const error = useAppUpdate((s) => s.error);

  const title =
    status === "installing"
      ? "Updating…"
      : status === "done"
        ? "Update installed"
        : status === "install-failed"
          ? "Update failed"
          : desktop && desktopReady
            ? "Update ready"
            : "Update available";

  return (
    <div className="tm-rail-update" role="status" aria-live="polite" data-testid="rail-update-card">
      <div className="tm-rail-update-head">
        <span className="tm-rail-update-title">
          <ArrowDownCircle size={14} strokeWidth={1.8} aria-hidden />
          <span>{title}</span>
          {version && <span className="tm-rail-update-ver tm-tabular">v{version}</span>}
        </span>
        {status !== "installing" && (
          <button
            type="button"
            className="tm-rail-update-dismiss"
            aria-label="Dismiss update notice"
            onClick={() => appUpdate.dismiss()}
            data-testid="rail-update-dismiss"
          >
            <X size={13} strokeWidth={1.8} aria-hidden />
          </button>
        )}
      </div>

      {status === "available" && (
        <button
          type="button"
          className="tm-rail-update-btn"
          onClick={() => void appUpdate.installNow("rail")}
          data-testid="rail-update-install"
        >
          {desktop ? (desktopReady ? "Restart to update" : "Update & restart") : "Install update"}
        </button>
      )}

      {status === "install-failed" && (
        <>
          <p className="tm-rail-update-note is-error" data-testid="rail-update-error">
            {error ?? "Couldn’t install the update."}
          </p>
          <button
            type="button"
            className="tm-rail-update-btn"
            onClick={() => void appUpdate.installNow("rail")}
            data-testid="rail-update-retry"
          >
            Try again
          </button>
        </>
      )}

      {status === "installing" && (
        <>
          <progress
            className="tm-rail-update-progress"
            aria-label="Update download"
            max={progress?.total || undefined}
            value={progress?.total ? progress.downloaded : undefined}
            data-testid="rail-update-progress"
          />
          <p className="tm-rail-update-note">{formatInstallProgress(progress, sizeText, desktopReady)}</p>
        </>
      )}

      {status === "done" && (
        <p className="tm-rail-update-note">Restart Taskmaster to finish applying.</p>
      )}
    </div>
  );
});

const RailUpdatePrompt = memo(function RailUpdatePrompt() {
  const visible = useAppUpdate(selectShowRailUpdateCard);
  if (!visible) return null;
  return <RailUpdateCard />;
});

const SettingsUpdateDot = memo(function SettingsUpdateDot() {
  const showDot = useAppUpdate(selectShowRailSettingsDot);
  if (!showDot) return null;
  return (
    <span
      className="tm-rail-update-dot"
      aria-label="Update available"
      data-testid="rail-settings-update-dot"
    />
  );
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
  activeView: "room" | "needs" | "promises" | "history" | "code" | "settings";
  addingBot: boolean;
  newBotBtnRef: React.RefObject<HTMLButtonElement | null>;
  onToggleAddBot: (next: boolean) => void;
  onOpenPalette: () => void;
  onPick: () => void;
}) {
  const bots = useStore((s) => s.bots);
  const needsCount = useStore(selectNeedsCount);
  const activePromises = useStore(selectActivePromisesCount);
  const showUpdateCard = useAppUpdate(selectShowRailUpdateCard);

  const rail = useRef<HTMLElement>(null);
  const mark = useRef<HTMLDivElement>(null);
  const rows = useRef<HTMLElement>(null);
  const order = bots.map((b) => b.id).join();
  useMarker(rail, mark, `${activeView}/${activeBotId}/${addingBot}/${order}/${showUpdateCard}`);
  useShuffle(rows, order, { from: [-18, 0], out: { transform: "translateX(-40px) scale(0.92)", opacity: 0 } });

  const openBot = useCallback(
    (id: string) => {
      onPick();
      go(id === DEFAULT_BOT_ID ? "/" : `/bot/${encodeURIComponent(id)}`);
    },
    [onPick],
  );

  return (
    <aside ref={rail} className="tm-rail" aria-label="Taskmaster navigation" data-testid="shell-rail">
      <div ref={mark} className="tm-flow-mark" aria-hidden><i /></div>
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

      <nav ref={rows} className="tm-rail-bots" aria-label="Bots">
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
          onPointerEnter={preloadNeeds}
          onFocus={preloadNeeds}
          onClick={() => { onPick(); go("/needs"); }}
          data-testid="rail-needs"
        >
          <Bell size={15} strokeWidth={1.7} aria-hidden />
          <span className="tm-rail-link-label">Needs you</span>
          {needsCount > 0 && (
            <span key={needsCount} className="tm-rail-count tm-tabular" data-testid="rail-needs-count">
              {needsCount}
            </span>
          )}
        </button>

        <button
          type="button"
          className={`tm-rail-link ${activeView === "promises" ? "is-current" : ""}`}
          aria-current={activeView === "promises" ? "page" : undefined}
          onPointerEnter={preloadPromises}
          onFocus={preloadPromises}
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
          onPointerEnter={preloadHistory}
          onFocus={preloadHistory}
          onClick={() => { onPick(); go("/history"); }}
          data-testid="rail-history"
        >
          <History size={15} strokeWidth={1.7} aria-hidden />
          <span className="tm-rail-link-label">History</span>
        </button>

        <button
          type="button"
          className={`tm-rail-link ${activeView === "code" ? "is-current" : ""}`}
          aria-current={activeView === "code" ? "page" : undefined}
          onPointerEnter={preloadCode}
          onFocus={preloadCode}
          onClick={() => { onPick(); go("/code"); }}
          data-testid="rail-code"
        >
          <Code2 size={15} strokeWidth={1.7} aria-hidden />
          <span className="tm-rail-link-label">Code</span>
        </button>
      </nav>

      <div className="tm-rail-foot">
        <RailUpdatePrompt />
        <button
          type="button"
          className={`tm-rail-link ${activeView === "settings" ? "is-current" : ""}`}
          aria-current={activeView === "settings" ? "page" : undefined}
          onPointerEnter={preloadSettings}
          onFocus={preloadSettings}
          onClick={() => { onPick(); go("/settings"); }}
          data-testid="rail-settings"
        >
          <Settings size={15} strokeWidth={1.7} aria-hidden />
          <span className="tm-rail-link-label">Settings</span>
          <SettingsUpdateDot />
        </button>
      </div>
    </aside>
  );
});

/** The air behind everything. Two layers and one fade, so only the compositor works. */
const SkyLayers = memo(function SkyLayers({ top, low, bot, accent }: { top: string; low: string; bot: string; accent: string }) {
  const [layers, setLayers] = useState([{ id: 0, top, low }]);
  const newest = layers[layers.length - 1]!;
  if (newest.top !== top || newest.low !== low) setLayers([newest, { id: newest.id + 1, top, low }]);
  const drops = useRef<HTMLDivElement>(null);
  const shown = useRef(bot);
  useEffect(() => {
    if (shown.current !== bot && drops.current) wave(drops.current, accent);
    shown.current = bot;
  }, [bot, accent]);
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
      <div ref={drops} />
    </div>
  );
});

export function Shell() {
  const appearance = useAppearance();
  const loc = useNextLocation();
  const defaultBotId = useStore((s) => s.defaultBotId);
  const error = useStore((s) => s.error);
  const reconnecting = useStore((s) => s.reconnecting);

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
    appUpdate.start();
    return () => {
      appUpdate.stop();
      store.stop();
    };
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
  const airBot = useStore((s) => selectBotMap(s.bots).get(lastRoom.current) ?? null);
  const { accent } = botPalette(airBot);
  const sky = skyFor(accent, appearance.resolvedTheme);

  // A place further down the list comes from below, one further up from above.
  const stage = useRef<HTMLElement>(null);
  const railAt = useStore((s) => (activeBotId ? s.bots.findIndex((b) => b.id === activeBotId) : 1000 + ["needs", "promises", "history", "code", "settings"].indexOf(loc.view)));
  const railWas = useRef(railAt);
  if (railWas.current !== railAt) {
    way.dir = railAt > railWas.current ? 1 : -1;
    railWas.current = railAt;
  }
  const viewWas = useRef(loc.view);
  useLayoutEffect(() => {
    if (viewWas.current === loc.view) return;
    viewWas.current = loc.view;
    // The pages do this in CSS, because their code may arrive a moment later than the press.
    const room = stage.current?.querySelector(".tm-room");
    if (room) travel(room, 0, way.dir * 54);
  }, [loc.view]);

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
      <SkyLayers top={sky.top} low={sky.low} bot={lastRoom.current} accent={accent} />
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

      <main ref={stage} className="tm-stage" style={{ "--way": way.dir } as React.CSSProperties} id="main-content">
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

          {loc.view === "code" && (
            <Suspense fallback={<section className="tm-page" aria-busy="true" />}>
              <CodePage threadId={loc.threadId} fresh={loc.fresh} composerRef={composerRef} onMobileBack={openMobileList} />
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

      <Notices />
    </div>
  );
}
