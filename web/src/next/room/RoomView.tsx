import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState, type CSSProperties, type TouchEvent } from "react";
import { ArrowLeft, AudioLines, Monitor, X } from "lucide-react";
import type { BotPage, ComputerSession } from "../../api";
import { welcomeCards } from "../../components/botWelcome";
import { store, useStore } from "../store/clientStore";
import { botPalette, isBotFirst, nonUserSessionLabel } from "../store/humanize";
import { go } from "../store/router";
import {
  indexRoutinesByBot,
  indexSessionsByBot,
  normalizeBotId,
  selectBotStatus,
  selectDayLine,
  selectNeeds,
} from "../store/selectors";
import { CardAsk } from "../ui/AskView";
import { NextMarkdown } from "../ui/NextMarkdown";
import { LiveWindow } from "../window/LiveWindow";
import { BotMenu } from "./BotMenu";
import { Composer } from "./Composer";
import { DayLine } from "./DayLine";
import { TurnItem } from "./TurnItem";
import "./room.css";

const TalkView = lazy(() => import("../talk/TalkView"));

function usesScreen(session: ComputerSession): boolean {
  return session.steps.some((s) => /browser_|computer_(act|screen|inspect|macro)/.test(s.tool));
}

const EMPTY_PAGES: BotPage[] = [];

function LiveStatusLine({
  botId,
  hasRunning,
  fallback,
}: {
  botId: string;
  hasRunning: boolean;
  fallback: string;
}) {
  const [nowSec, setNowSec] = useState(() => Math.floor(Date.now() / 1000));
  const sessions = useStore((s) => s.sessions);
  const details = useStore((s) => s.sessionDetails);
  const routines = useStore((s) => s.routines);
  const needs = useStore(selectNeeds);

  useEffect(() => {
    if (!hasRunning) return;
    const t = window.setInterval(() => setNowSec(Math.floor(Date.now() / 1000)), 1000);
    return () => window.clearInterval(t);
  }, [hasRunning]);

  if (!hasRunning) return <span className="tm-room-status tm-tabular">{fallback}</span>;
  const botSessions = indexSessionsByBot(sessions).get(botId) ?? [];
  const botRoutines = indexRoutinesByBot(routines).get(botId) ?? [];
  const botNeeds = needs.filter((n) => n.botId === botId);
  const { line } = selectBotStatus(botSessions, botRoutines, botNeeds, nowSec, details);
  return <span className="tm-room-status tm-tabular">{line}</span>;
}

export function RoomView({
  botId: rawBotId,
  focusSessionId,
  focusPageId,
  resolvedTheme,
  composerRef,
  onMobileBack,
  onWindowStateChange,
}: {
  botId: string;
  focusSessionId: string | null;
  focusPageId: string | null;
  resolvedTheme: "light" | "dark";
  composerRef: React.RefObject<HTMLTextAreaElement | null>;
  onMobileBack: () => void;
  onWindowStateChange: (closeFn: (() => void) | null) => void;
}) {
  const botId = normalizeBotId(rawBotId);
  const bots = useStore((s) => s.bots);
  const sessions = useStore((s) => s.sessions);
  const sessionDetails = useStore((s) => s.sessionDetails);
  const loadedCount = useStore((s) => s.loadedCountByBot[botId] ?? 16);
  const loadingOlder = useStore((s) => Boolean(s.loadingOlderByBot[botId]));
  const cardsByBot = useStore((s) => s.cardsByBot[botId]);
  const pages = useStore((s) => s.pagesByBot[botId] ?? EMPTY_PAGES);
  const routines = useStore((s) => s.routines);
  const liveScreen = useStore((s) => s.liveScreen);
  const windowDismissed = useStore((s) => s.windowDismissedFor[botId]);
  const pendingPrompt = useStore((s) => s.pendingPromptByBot[botId]);
  const allNeeds = useStore(selectNeeds);

  const [draft, setDraft] = useState("");
  const [talking, setTalking] = useState(false);
  const endTalk = useCallback(() => setTalking(false), []);
  const [openPage, setOpenPage] = useState<BotPage | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const topSentinelRef = useRef<HTMLDivElement>(null);
  const columnRef = useRef<HTMLDivElement>(null);
  const followRef = useRef(true);
  const swipeStartRef = useRef<{ x: number; y: number } | null>(null);

  const bot = useMemo(() => bots.find((b) => b.id === botId) ?? null, [bots, botId]);
  const palette = useMemo(() => botPalette(bot), [bot]);

  const botSessions = useMemo(() => indexSessionsByBot(sessions).get(botId) ?? [], [sessions, botId]);
  const botRoutines = useMemo(() => indexRoutinesByBot(routines).get(botId) ?? [], [routines, botId]);
  const botNeeds = useMemo(() => allNeeds.filter((n) => n.botId === botId), [allNeeds, botId]);

  const statusInfo = useMemo(
    () => selectBotStatus(botSessions, botRoutines, botNeeds, Math.floor(Date.now() / 1000), sessionDetails),
    [botSessions, botRoutines, botNeeds, sessionDetails],
  );

  const dayLine = useMemo(
    () => selectDayLine(botSessions, botRoutines, Date.now()),
    [botSessions, botRoutines],
  );

  const visibleSummaries = useMemo(
    () => botSessions.slice(-loadedCount),
    [botSessions, loadedCount],
  );
  const hasOlder = botSessions.length > visibleSummaries.length;

  const runningSummary = useMemo(
    () => [...botSessions].reverse().find((s) => (sessionDetails[s.id]?.status ?? s.status) === "running") ?? null,
    [botSessions, sessionDetails],
  );

  // Active session eligible to open The Window: running or waiting with a browser/screen frame.
  const activeWindowSession = useMemo(() => {
    const candidate = [...botSessions]
      .reverse()
      .find((s) => {
        const st = sessionDetails[s.id]?.status ?? s.status;
        return st === "running" || st === "needs_human";
      });
    if (!candidate) return null;
    return sessionDetails[candidate.id] ?? null;
  }, [botSessions, sessionDetails]);

  const windowFrame = activeWindowSession && liveScreen?.sessionId === activeWindowSession.id ? liveScreen : null;
  const hasWindowFrame = Boolean(activeWindowSession && windowFrame);
  const windowOpen = Boolean(
    hasWindowFrame && activeWindowSession && windowDismissed !== activeWindowSession.id,
  );

  // Look over the bot's shoulder only while it uses a browser or its screen, and only if the view is wanted.
  const watchId =
    activeWindowSession && windowDismissed !== activeWindowSession.id && usesScreen(activeWindowSession)
      ? activeWindowSession.id
      : null;
  useEffect(() => {
    if (!watchId) return;
    store.startScreenPolling(watchId);
    return () => store.stopScreenPolling();
  }, [watchId]);

  useEffect(() => {
    if (windowOpen && activeWindowSession) {
      onWindowStateChange(() => store.closeWindow(botId, activeWindowSession.id));
    } else {
      onWindowStateChange(null);
    }
    return () => onWindowStateChange(null);
  }, [windowOpen, activeWindowSession, botId, onWindowStateChange]);

  useEffect(() => {
    void store.loadRoom(botId);
    setOpenPage(null);
    setTalking(false);
  }, [botId]);

  useEffect(() => {
    if (botSessions.length > 0) void store.loadRoom(botId);
  }, [botId, botSessions.length]);

  useEffect(() => {
    if (!focusPageId) return;
    const hit = pages.find((p) => p.id === focusPageId);
    if (hit) setOpenPage(hit);
  }, [focusPageId, pages]);

  // Load older turns automatically when scrolling near top of transcript.
  useEffect(() => {
    const sentinel = topSentinelRef.current;
    const scroller = scrollRef.current;
    if (!sentinel || !scroller || !hasOlder) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting) && !loadingOlder) {
          const prevHeight = scroller.scrollHeight;
          void store.loadOlderTurns(botId).then(() => {
            requestAnimationFrame(() => {
              const diff = scroller.scrollHeight - prevHeight;
              if (diff > 0) scroller.scrollTop += diff;
            });
          });
        }
      },
      { root: scroller, rootMargin: "120px 0px 0px 0px" },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [botId, hasOlder, loadingOlder]);

  // Scroll to bottom when new turns arrive, or jump to requested session.
  const latestId = visibleSummaries[visibleSummaries.length - 1]?.id ?? null;
  useEffect(() => {
    if (focusSessionId) {
      followRef.current = false;
      void store.ensureSessionLoaded(botId, focusSessionId).then(() => {
        requestAnimationFrame(() => {
          document.querySelector(`[data-session-id="${CSS.escape(focusSessionId)}"]`)?.scrollIntoView({ block: "center" });
        });
      });
      return;
    }
    followRef.current = true;
    const scroller = scrollRef.current;
    if (scroller) scroller.scrollTop = scroller.scrollHeight;
  }, [botId, latestId, pendingPrompt, focusSessionId]);

  // Follow a growing reply while the person is at the end, and leave them alone once they scroll up.
  useEffect(() => {
    const scroller = scrollRef.current;
    const column = columnRef.current;
    if (!scroller || !column) return;
    // Turns above settle to their real height after paint, and the browser moves the scroll
    // position for that by itself. Only going up right after real input is the person's doing.
    let last = scroller.scrollTop;
    let touched = -Infinity;
    const onInput = () => { touched = performance.now(); };
    const inputs = ["wheel", "touchmove", "pointerdown", "keydown"] as const;
    for (const name of inputs) scroller.addEventListener(name, onInput, { passive: true });
    const onScroll = () => {
      const top = scroller.scrollTop;
      if (scroller.scrollHeight - top - scroller.clientHeight < 80) followRef.current = true;
      else if (top < last && performance.now() - touched < 1200) followRef.current = false;
      last = top;
    };
    const observer = new ResizeObserver(() => {
      if (followRef.current) scroller.scrollTop = scroller.scrollHeight;
    });
    scroller.addEventListener("scroll", onScroll, { passive: true });
    observer.observe(scroller);
    observer.observe(column);
    return () => {
      scroller.removeEventListener("scroll", onScroll);
      for (const name of inputs) scroller.removeEventListener(name, onInput);
      observer.disconnect();
    };
  }, []);

  const jumpToSession = (sessionId: string) => {
    followRef.current = false;
    void store.ensureSessionLoaded(botId, sessionId).then(() => {
      requestAnimationFrame(() => {
        document.querySelector(`[data-session-id="${CSS.escape(sessionId)}"]`)?.scrollIntoView({
          behavior: "smooth",
          block: "center",
        });
      });
    });
  };

  // Partition open cards: those attached to a rendered turn vs unattached cards at the foot.
  const openCards = useMemo(
    () => (cardsByBot ?? []).filter((c) => c.status === "open" && c.kind !== "result" && c.kind !== "team"),
    [cardsByBot],
  );
  const renderedSessionIds = useMemo(() => new Set(visibleSummaries.map((s) => s.id)), [visibleSummaries]);
  const cardsBySessionId = useMemo(() => {
    const map = new Map<string, typeof openCards>();
    for (const card of openCards) {
      if (card.session_id && renderedSessionIds.has(card.session_id)) {
        const list = map.get(card.session_id);
        if (list) list.push(card);
        else map.set(card.session_id, [card]);
      }
    }
    return map;
  }, [openCards, renderedSessionIds]);
  const trailingCards = useMemo(
    () => openCards.filter((c) => !c.session_id || !renderedSessionIds.has(c.session_id)),
    [openCards, renderedSessionIds],
  );

  const suggestions = useMemo(() => (bot ? welcomeCards(bot).slice(0, 4) : []), [bot]);
  const latestSettledReply = useMemo(() => {
    const last = visibleSummaries[visibleSummaries.length - 1];
    if (!last) return "";
    const detail = sessionDetails[last.id];
    if (detail?.status === "done" && detail.final_reply) {
      const lead = isBotFirst(detail) ? `, ${nonUserSessionLabel(detail)}` : " replied";
      return `${bot?.name || "Bot"}${lead}: ${detail.final_reply.slice(0, 180)}`;
    }
    return "";
  }, [visibleSummaries, sessionDetails, bot?.name]);

  const roomVars = useMemo(
    () =>
      ({
        "--bot-accent": palette.accent,
        "--bot-btn-bg": palette.buttonBg,
        "--bot-btn-ink": palette.onButton,
        "--bot-accent-ink": resolvedTheme === "dark" ? palette.accentDark : palette.accentLight,
      }) as CSSProperties,
    [palette, resolvedTheme],
  );

  const onTouchStart = (e: TouchEvent<HTMLElement>) => {
    const touch = e.touches[0];
    if (touch && touch.clientX <= 28) {
      swipeStartRef.current = { x: touch.clientX, y: touch.clientY };
    } else {
      swipeStartRef.current = null;
    }
  };

  const onTouchEnd = (e: TouchEvent<HTMLElement>) => {
    const start = swipeStartRef.current;
    swipeStartRef.current = null;
    const touch = e.changedTouches[0];
    if (!start || !touch) return;
    const dx = touch.clientX - start.x;
    const dy = Math.abs(touch.clientY - start.y);
    if (dx > 64 && dy < 48) onMobileBack();
  };

  const botName = bot?.name || "Taskmaster";

  return (
    <div
      className={`tm-room-layout ${windowOpen ? "has-window" : ""}`}
      style={roomVars}
      onTouchStart={onTouchStart}
      onTouchEnd={onTouchEnd}
      data-testid="bot-room"
      data-bot-id={botId}
    >
      {talking && (
        <Suspense fallback={null}>
          <TalkView bot={bot} botId={botId} botName={botName} onClose={endTalk} />
        </Suspense>
      )}
      <section className="tm-room" aria-label={`${botName} conversation`}>
        <header className="tm-room-head">
          <div className="tm-room-head-inner">
            <button
              type="button"
              className="tm-icon-btn tm-mobile-back"
              aria-label="All bots"
              onClick={onMobileBack}
              data-testid="mobile-back-btn"
            >
              <ArrowLeft size={18} strokeWidth={1.7} aria-hidden />
            </button>

            <div className="tm-room-id">
              <h1 className="tm-room-name">{botName}</h1>
              <LiveStatusLine
                botId={botId}
                hasRunning={statusInfo.state === "working"}
                fallback={statusInfo.line}
              />
            </div>

            <div className="tm-room-head-actions">
              {hasWindowFrame && !windowOpen && activeWindowSession && (
                <button
                  type="button"
                  className="tm-btn-subtle"
                  onClick={() => store.reopenWindow(botId, activeWindowSession.id)}
                  data-testid="reopen-window-btn"
                >
                  <Monitor size={14} strokeWidth={1.7} aria-hidden />
                  <span>Show window</span>
                </button>
              )}
              <button
                type="button"
                className="tm-btn-subtle"
                aria-label={`Talk to ${botName}`}
                onClick={() => setTalking(true)}
                data-testid="talk-btn"
              >
                <AudioLines size={15} strokeWidth={1.7} aria-hidden />
                <span>Talk</span>
              </button>
              {bot && <BotMenu bot={bot} pages={pages} onOpenPage={setOpenPage} />}
            </div>
          </div>
        </header>

        <DayLine
          bot={bot}
          state={statusInfo.state}
          past={dayLine.past}
          future={dayLine.future}
          onSelectPast={jumpToSession}
          onSelectFuture={(routineId) => go(`/promises?id=${encodeURIComponent(routineId)}`)}
        />

        <div className="tm-room-scroll" ref={scrollRef}>
          <div className="tm-room-column" ref={columnRef}>
            {openPage ? (
              <div className="tm-page-sheet" data-testid="saved-page-view">
                <div className="tm-page-sheet-head">
                  <h2>{openPage.title}</h2>
                  <button
                    type="button"
                    className="tm-icon-btn"
                    aria-label="Close page"
                    onClick={() => setOpenPage(null)}
                  >
                    <X size={16} aria-hidden />
                  </button>
                </div>
                {openPage.summary && <p className="tm-page-sheet-summary">{openPage.summary}</p>}
                <NextMarkdown text={openPage.markdown} />
              </div>
            ) : visibleSummaries.length === 0 && !pendingPrompt ? (
              <div className="tm-empty-room" data-testid="empty-room">
                <p className="tm-empty-greeting">
                  {bot?.greeting?.trim() || `Ask ${botName} to take something off your plate.`}
                </p>
                {bot?.tagline && <p className="tm-empty-sub">{bot.tagline}</p>}
                {suggestions.length > 0 && (
                  <div className="tm-suggestions" role="list" aria-label="Things you can ask">
                    {suggestions.map((item, idx) => (
                      <button
                        key={idx}
                        type="button"
                        role="listitem"
                        className="tm-suggestion-row"
                        onClick={() => {
                          setDraft(item.prompt);
                          composerRef.current?.focus();
                        }}
                      >
                        {item.prompt}
                      </button>
                    ))}
                  </div>
                )}
              </div>
            ) : (
              <div className="tm-transcript" role="log" aria-label="Conversation">
                {hasOlder && (
                  <div ref={topSentinelRef} className="tm-older-row">
                    <button
                      type="button"
                      className="tm-btn-text"
                      disabled={loadingOlder}
                      onClick={() => void store.loadOlderTurns(botId)}
                    >
                      {loadingOlder ? "Loading earlier…" : "Load earlier"}
                    </button>
                  </div>
                )}

                {visibleSummaries.map((summary) => (
                  <TurnItem
                    key={summary.id}
                    botId={botId}
                    bot={bot}
                    summary={summary}
                    detail={sessionDetails[summary.id]}
                    cards={cardsBySessionId.get(summary.id) ?? []}
                  />
                ))}

                {pendingPrompt && (
                  <div className="tm-turn is-active" data-testid="pending-turn">
                    <div className="tm-user-turn">
                      <div className="tm-user-text">{pendingPrompt}</div>
                    </div>
                    <div className="tm-bot-turn">
                      <p className="tm-notice-line">Starting…</p>
                    </div>
                  </div>
                )}

                {trailingCards.map((card) => (
                  <CardAsk key={card.id} botId={botId} card={card} />
                ))}

              </div>
            )}
          </div>
        </div>

        <div className="sr-only" aria-live="polite" aria-atomic="true">
          {latestSettledReply}
        </div>

        <div className="tm-composer-dock">
          <div className="tm-room-column">
            <Composer
              botId={botId}
              botName={botName}
              runningSessionId={runningSummary?.id ?? null}
              inputRef={composerRef}
              draft={draft}
              onDraftChange={setDraft}
            />
          </div>
        </div>
      </section>

      {windowOpen && activeWindowSession && windowFrame && (
        <LiveWindow
          botId={botId}
          session={activeWindowSession}
          frame={windowFrame}
          onClose={() => undefined}
        />
      )}
    </div>
  );
}
