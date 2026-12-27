import { lazy, memo, Suspense, useCallback, useEffect, useMemo, useRef, useState, type CSSProperties, type TouchEvent } from "react";
import { ArrowLeft, AudioLines, Monitor, Orbit, X } from "lucide-react";
import type { BotPage } from "../../api";
import { welcomeCards } from "../../components/botWelcome";
import { store, useStore } from "../store/clientStore";
import { botPalette, formatElapsed } from "../store/humanize";
import { go } from "../store/router";
import { CardAsk } from "../ui/AskView";
import { NextMarkdown } from "../ui/NextMarkdown";
import { LiveWindow } from "../window/LiveWindow";
import { LiveScreenClient } from "../window/screenStream";
import { BotMenu } from "./BotMenu";
import { Composer } from "./Composer";
import { DayLine } from "./DayLine";
import {
  normalizeBotId,
  sameRefArray,
  sameRoomDayLine,
  sameRoomStatus,
  sameRoomTurnList,
  sameRoomWindow,
  selectLatestSettledReply,
  selectRoomDayLine,
  selectRoomOpenWaits,
  selectRoomQueuedMessages,
  selectRoomStatus,
  selectRoomTurnList,
  selectRoomWindow,
  selectTrailingCards,
  useRoomStore,
} from "./roomSelectors";
import type { DayMark } from "../store/types";
import type { World } from "../world/engine";
import { skyFor } from "../world/sky";
import { WorldStage } from "../world/WorldStage";
import { TurnItem } from "./TurnItem";
import { WaitStrip } from "./WaitStrip";
import "./room.css";

const TalkView = lazy(() => import("../talk/TalkView"));

const EMPTY_PAGES: BotPage[] = [];

/** 1 tick/sec for 1 mounted room header while running and visible; updates only its own text node. */
const RunningStatusText = memo(function RunningStatusText({ startUnix }: { startUnix: number }) {
  const spanRef = useRef<HTMLSpanElement>(null);

  useEffect(() => {
    const el = spanRef.current;
    if (!el) return;
    const paint = () => {
      const next = `Working for ${formatElapsed(Math.floor(Date.now() / 1000) - startUnix)}`;
      if (el.textContent !== next) el.textContent = next;
    };
    let timer: number | null = null;
    const sync = () => {
      if (document.hidden) {
        if (timer !== null) {
          window.clearInterval(timer);
          timer = null;
        }
        return;
      }
      paint();
      if (timer === null) timer = window.setInterval(paint, 1000);
    };
    sync();
    document.addEventListener("visibilitychange", sync);
    return () => {
      document.removeEventListener("visibilitychange", sync);
      if (timer !== null) window.clearInterval(timer);
    };
  }, [startUnix]);

  return (
    <span ref={spanRef} className="tm-room-status tm-tabular">
      {`Working for ${formatElapsed(Math.floor(Date.now() / 1000) - startUnix)}`}
    </span>
  );
});

const LiveStatusLine = memo(function LiveStatusLine({
  runningCreatedAt,
  fallback,
}: {
  runningCreatedAt: number | null;
  fallback: string;
}) {
  if (runningCreatedAt !== null) {
    return <RunningStatusText key={runningCreatedAt} startUnix={runningCreatedAt} />;
  }
  return <span className="tm-room-status tm-tabular">{fallback}</span>;
});

function prefersReducedMotion(): boolean {
  if (typeof document !== "undefined" && document.documentElement.dataset.motion === "reduced") return true;
  if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
    return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  }
  return false;
}

export function RoomView({
  botId: rawBotId,
  focusSessionId,
  focusSeq,
  focusPageId,
  resolvedTheme,
  composerRef,
  onMobileBack,
  onWindowStateChange,
}: {
  botId: string;
  focusSessionId: string | null;
  focusSeq: number;
  focusPageId: string | null;
  resolvedTheme: "light" | "dark";
  composerRef: React.RefObject<HTMLTextAreaElement | null>;
  onMobileBack: () => void;
  onWindowStateChange: (closeFn: (() => void) | null) => void;
}) {
  const botId = normalizeBotId(rawBotId);

  const ready = useStore((s) => s.ready);
  const bot = useStore(useCallback((s) => s.bots.find((b) => b.id === botId) ?? null, [botId]));
  const botName = bot?.name || "Taskmaster";
  const loadingOlder = useStore(useCallback((s) => Boolean(s.loadingOlderByBot[botId]), [botId]));
  const pages = useStore(useCallback((s) => s.pagesByBot[botId] ?? EMPTY_PAGES, [botId]));
  const pendingPrompt = useStore(useCallback((s) => s.pendingPromptByBot[botId] ?? null, [botId]));

  const turnList = useRoomStore(
    useCallback((s) => selectRoomTurnList(s, botId), [botId]),
    sameRoomTurnList,
  );
  const statusInfo = useRoomStore(
    useCallback((s) => selectRoomStatus(s, botId), [botId]),
    sameRoomStatus,
  );
  const dayLine = useRoomStore(
    useCallback((s) => selectRoomDayLine(s, botId), [botId]),
    sameRoomDayLine,
  );
  const windowInfo = useRoomStore(
    useCallback((s) => selectRoomWindow(s, botId), [botId]),
    sameRoomWindow,
  );
  const trailingCards = useRoomStore(
    useCallback((s) => selectTrailingCards(s, botId), [botId]),
    sameRefArray,
  );
  const openWaits = useRoomStore(
    useCallback((s) => selectRoomOpenWaits(s, botId), [botId]),
    sameRefArray,
  );
  const queuedMessages = useRoomStore(
    useCallback((s) => selectRoomQueuedMessages(s, botId), [botId]),
    sameRefArray,
  );
  const latestSettledReply = useStore(
    useCallback((s) => selectLatestSettledReply(s, botId, botName), [botId, botName]),
  );

  const [talking, setTalking] = useState(false);
  const endTalk = useCallback(() => setTalking(false), []);
  const [openPage, setOpenPage] = useState<BotPage | null>(null);
  const [markedSessionId, setMarkedSessionId] = useState<string | null>(null);
  const markTimerRef = useRef<number | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const topSentinelRef = useRef<HTMLDivElement>(null);
  const columnRef = useRef<HTMLDivElement>(null);
  const followRef = useRef(true);
  const swipeStartRef = useRef<{ x: number; y: number } | null>(null);
  const fillDraftRef = useRef<((next: string) => void) | null>(null);

  const markTurn = useCallback((sessionId: string) => {
    setMarkedSessionId(sessionId);
    if (markTimerRef.current !== null) window.clearTimeout(markTimerRef.current);
    markTimerRef.current = window.setTimeout(() => {
      markTimerRef.current = null;
      setMarkedSessionId(null);
    }, 2200);
  }, []);

  useEffect(() => () => {
    if (markTimerRef.current !== null) window.clearTimeout(markTimerRef.current);
  }, []);

  const [live, setLive] = useState(false);
  const onWorld = useCallback((w: World | null) => setLive(w !== null), []);
  const [overview, setOverview] = useState(false);
  const roomRef = useRef<HTMLElement>(null);
  const leaveOverview = useCallback(() => setOverview(false), []);

  useEffect(() => {
    if (!overview) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      e.preventDefault();
      setOverview(false);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [overview]);

  // The sheet swings in as the camera reaches the next island. One composited move per visit.
  const lastBot = useRef(botId);
  useEffect(() => {
    if (lastBot.current === botId) return;
    lastBot.current = botId;
    setOverview(false);
    if (prefersReducedMotion()) return;
    roomRef.current?.animate?.(
      [{ transform: "perspective(1600px) translateX(34px) rotateY(-7deg)" }, { transform: "perspective(1600px) translateX(0) rotateY(0deg)" }],
      { duration: 520, easing: "cubic-bezier(0.22, 1, 0.36, 1)" },
    );
  }, [botId]);

  const palette = useMemo(() => botPalette(bot), [bot]);

  const visibleIds = turnList.ids;
  const hasOlder = turnList.hasOlder;
  const { activeSessionId, session: activeWindowSession, frame: windowFrame, hasWindowFrame, windowOpen, watchId } =
    windowInfo;

  // When a bot starts using a browser or screen before `latest_screen` arrives, open the stream
  // just long enough to seed the first frame; once `LiveWindow` mounts, it owns the stream directly.
  useEffect(() => {
    if (!watchId || windowOpen) return;
    const client = new LiveScreenClient({
      sessionId: watchId,
      onFrame: (next) => {
        client.stop();
        store.seedLiveScreen(watchId, {
          mime: next.mime,
          data: next.data,
          info: next.info ?? "",
          hash: next.hash,
          sessionId: watchId,
        });
      },
    });
    client.start();
    return () => client.stop();
  }, [watchId, windowOpen]);

  useEffect(() => {
    if (windowOpen && activeSessionId) {
      onWindowStateChange(() => store.closeWindow(botId, activeSessionId));
    } else {
      onWindowStateChange(null);
    }
    return () => onWindowStateChange(null);
  }, [windowOpen, activeSessionId, botId, onWindowStateChange]);

  useEffect(() => {
    void store.loadRoom(botId);
    setOpenPage(null);
    setTalking(false);
  }, [botId]);

  useEffect(() => {
    if (turnList.totalCount > 0) void store.loadRoom(botId);
  }, [botId, turnList.totalCount]);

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

  // Scroll to requested turn (even if older than the initial page) and briefly mark it.
  // If the turn is gone, open the room normally at the latest turn.
  useEffect(() => {
    if (!focusSessionId) return;
    if (!ready) return;
    let cancelled = false;
    followRef.current = false;
    void store.ensureSessionLoaded(botId, focusSessionId).then((found) => {
      if (cancelled) return;
      if (!found) {
        followRef.current = true;
        const scroller = scrollRef.current;
        if (scroller) scroller.scrollTop = scroller.scrollHeight;
        return;
      }
      requestAnimationFrame(() => {
        requestAnimationFrame(() => {
          if (cancelled) return;
          const el = document.querySelector(`[data-session-id="${CSS.escape(focusSessionId)}"]`);
          if (el) {
            el.scrollIntoView({ behavior: prefersReducedMotion() ? "auto" : "smooth", block: "center" });
            markTurn(focusSessionId);
          } else {
            followRef.current = true;
            const scroller = scrollRef.current;
            if (scroller) scroller.scrollTop = scroller.scrollHeight;
          }
        });
      });
    });
    return () => {
      cancelled = true;
    };
  }, [botId, focusSessionId, focusSeq, ready, markTurn]);

  // Scroll to bottom when opening a room normally or when new turns / queued prompts arrive.
  const latestId = visibleIds[visibleIds.length - 1] ?? null;
  const queuedCount = queuedMessages.length;
  const wroteRef = useRef({ focusSessionId, pendingPrompt, queuedCount });
  useEffect(() => {
    const was = wroteRef.current;
    wroteRef.current = { focusSessionId, pendingPrompt, queuedCount };
    // On an older turn, stay there until the person writes something.
    const wrote = was.focusSessionId === focusSessionId && ((pendingPrompt && pendingPrompt !== was.pendingPrompt) || queuedCount > was.queuedCount);
    if (focusSessionId && !wrote) return;
    followRef.current = true;
    const scroller = scrollRef.current;
    if (scroller) scroller.scrollTop = scroller.scrollHeight;
  }, [botId, latestId, pendingPrompt, queuedCount, focusSessionId]);

  // Follow a growing reply while the person is at the end, and leave them alone once they scroll up.
  useEffect(() => {
    const scroller = scrollRef.current;
    const column = columnRef.current;
    if (!scroller || !column) return;
    // Turns above settle to their real height after paint, and the browser moves the scroll
    // position for that by itself. Only going up right after real input is the person's doing.
    let last = scroller.scrollTop;
    let touched = -Infinity;
    let cachedScrollHeight = scroller.scrollHeight;
    let cachedClientHeight = scroller.clientHeight;
    const onInput = () => { touched = performance.now(); };
    const inputs = ["wheel", "touchmove", "pointerdown", "keydown"] as const;
    for (const name of inputs) scroller.addEventListener(name, onInput, { passive: true });
    const onScroll = () => {
      const top = scroller.scrollTop;
      const dist = cachedScrollHeight - top - cachedClientHeight;
      if (dist < 80) followRef.current = true;
      else if (followRef.current && top < last && (performance.now() - touched < 1200 || scroller.scrollHeight === cachedScrollHeight)) {
        followRef.current = false;
      }
      last = top;
    };
    const observer = new ResizeObserver(() => {
      cachedScrollHeight = scroller.scrollHeight;
      cachedClientHeight = scroller.clientHeight;
      if (followRef.current && cachedScrollHeight - scroller.scrollTop - cachedClientHeight > 1) {
        scroller.scrollTop = cachedScrollHeight;
      }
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

  const jumpToSession = useCallback(
    (sessionId: string) => {
      followRef.current = false;
      void store.ensureSessionLoaded(botId, sessionId).then((found) => {
        if (!found) return;
        requestAnimationFrame(() => {
          requestAnimationFrame(() => {
            const el = document.querySelector(`[data-session-id="${CSS.escape(sessionId)}"]`);
            if (el) {
              el.scrollIntoView({
                behavior: prefersReducedMotion() ? "auto" : "smooth",
                block: "center",
              });
              markTurn(sessionId);
            }
          });
        });
      });
    },
    [botId, markTurn],
  );

  const selectFutureRoutine = useCallback((routineId: string) => {
    go(`/promises?id=${encodeURIComponent(routineId)}`);
  }, []);

  const dayMarks = useMemo(() => [...dayLine.past, ...dayLine.future], [dayLine]);
  const openMark = useCallback((mark: DayMark) => {
    if (mark.side === "past" && mark.sessionId) jumpToSession(mark.sessionId);
    else if (mark.routineId) selectFutureRoutine(mark.routineId);
  }, [jumpToSession, selectFutureRoutine]);
  const visitBot = useCallback((id: string) => {
    setOverview(false);
    go(`/bot/${encodeURIComponent(id)}`);
  }, []);
  const line = (
    <DayLine
      bot={bot}
      state={statusInfo.state}
      past={dayLine.past}
      future={dayLine.future}
      onSelectPast={jumpToSession}
      onSelectFuture={selectFutureRoutine}
    />
  );

  const suggestions = useMemo(() => (bot ? welcomeCards(bot).slice(0, 4) : []), [bot]);

  const roomVars = useMemo(
    () =>
      ({
        "--bot-accent": palette.accent,
        "--bot-btn-bg": palette.buttonBg,
        "--bot-btn-ink": palette.onButton,
        "--bot-accent-ink": resolvedTheme === "dark" ? palette.accentDark : palette.accentLight,
        "--room-painted-bg": skyFor(palette.accent, resolvedTheme).paper,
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

  return (
    <div
      className={`tm-room-layout ${windowOpen ? "has-window" : ""} ${overview && !windowOpen ? "is-overview" : ""}`}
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
      {!windowOpen && (
        <aside className={`tm-world-pane ${live ? "is-live" : ""}`} aria-label={`${botName}’s day`}>
          <WorldStage
            botId={botId}
            mode={overview ? "overview" : "room"}
            marks={dayMarks}
            onMark={openMark}
            onPick={visitBot}
            onWorld={onWorld}
          />
          {live && (
            <button
              type="button"
              className="tm-btn-subtle tm-world-far"
              aria-pressed={overview}
              onClick={() => (overview ? leaveOverview() : setOverview(true))}
              data-testid="world-overview-btn"
            >
              <Orbit size={15} strokeWidth={1.7} aria-hidden />
              <span>{overview ? `Back to ${botName}` : "All islands"}</span>
            </button>
          )}
          {line}
        </aside>
      )}
      <section className="tm-room" ref={roomRef} inert={overview && !windowOpen} aria-label={`${botName} conversation`}>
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
                runningCreatedAt={statusInfo.runningCreatedAt}
                fallback={statusInfo.line}
              />
            </div>

            <div className="tm-room-head-actions">
              {hasWindowFrame && !windowOpen && activeSessionId && (
                <button
                  type="button"
                  className="tm-btn-subtle"
                  onClick={() => store.reopenWindow(botId, activeSessionId)}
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

        {windowOpen && line}

        <WaitStrip waits={openWaits} />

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
            ) : visibleIds.length === 0 && !pendingPrompt && queuedMessages.length === 0 ? (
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
                          fillDraftRef.current?.(item.prompt);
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

                {visibleIds.map((sessionId) => (
                  <TurnItem
                    key={sessionId}
                    botId={botId}
                    bot={bot}
                    sessionId={sessionId}
                    marked={markedSessionId === sessionId}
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

                {queuedMessages.map((q) => (
                  <div key={q.id} className="tm-turn is-active" data-testid="queued-turn">
                    <div className="tm-user-turn">
                      <div className="tm-user-text">{q.text}</div>
                    </div>
                    <div className="tm-bot-turn">
                      <p className="tm-notice-line">{q.failed ? `Not sent. ${q.failed}` : "Waiting to send…"}</p>
                      <div className="tm-ask-actions">
                        {q.failed && (
                          <button type="button" className="tm-btn-text" onClick={() => store.resendQueued(q.id)}>
                            Send again
                          </button>
                        )}
                        <button type="button" className="tm-btn-text" onClick={() => store.removeQueuedMessage(q.id)}>
                          Remove
                        </button>
                      </div>
                    </div>
                  </div>
                ))}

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
              runningSessionId={statusInfo.runningSessionId}
              inputRef={composerRef}
              fillDraftRef={fillDraftRef}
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
