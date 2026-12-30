import { lazy, memo, Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type TouchEvent } from "react";
import { ArrowLeft, AudioLines, Monitor, Orbit, X } from "lucide-react";
import type { BotPage } from "../../api";
import { welcomeCards } from "../../components/botWelcome";
import { flySent, rise, timing, useShuffle, way } from "../motion/move";
import { SOFT } from "../motion/spring";
import { store, useStore } from "../store/clientStore";
import { botPalette, formatElapsed } from "../store/humanize";
import { go } from "../store/router";
import { selectBotMap } from "../store/selectors";
import { CardAsk, HandoffAsk } from "../ui/AskView";
import { NextMarkdown } from "../ui/NextMarkdown";
import { LiveWindow } from "../window/LiveWindow";
import { FirstRun } from "../everyday/FirstRun";
import { SentFiles } from "./Files";
import { LiveScreenClient } from "../window/screenStream";
import { BotMenu } from "./BotMenu";
import { Composer } from "./Composer";
import { DayLine } from "./DayLine";
import { followEnd, type Follower } from "./follow";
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
  selectTrailingAsks,
  selectTrailingCards,
  useRoomStore,
} from "./roomSelectors";
import type { DayMark } from "../store/types";
import type { World } from "../world/engine";
import { skyFor } from "../world/sky";
import { WorldStage } from "../world/WorldStage";
import { TurnItem } from "./TurnItem";
import { useUnfold } from "./unfold";
import { WaitStrip } from "./WaitStrip";
import "./room.css";

// It brings the window for choosing a folder along, which most visits never need.
const AskMemory = lazy(() => import("../memory/AskMemory").then((m) => ({ default: m.AskMemory })));

const TalkView = lazy(() => import("../talk/TalkView"));

const EMPTY_PAGES: BotPage[] = [];
const NOOP = () => {};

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
  talkAsked,
  onTalkTaken,
  focusPageId,
  resolvedTheme,
  composerRef,
  onMobileBack,
  onWindowStateChange,
}: {
  botId: string;
  focusSessionId: string | null;
  focusSeq: number;
  /** Someone pressed the desktop's Talk key. Pressed again, it ends the talk. */
  talkAsked: boolean;
  onTalkTaken: () => void;
  focusPageId: string | null;
  resolvedTheme: "light" | "dark";
  composerRef: React.RefObject<HTMLTextAreaElement | null>;
  onMobileBack: () => void;
  onWindowStateChange: (closeFn: (() => void) | null) => void;
}) {
  const botId = normalizeBotId(rawBotId);

  const ready = useStore((s) => s.ready);
  const bot = useStore(useCallback((s) => selectBotMap(s.bots).get(botId) ?? null, [botId]));
  const botName = bot?.name || "Taskmaster";
  const loadingOlder = useStore(useCallback((s) => Boolean(s.loadingOlderByBot[botId]), [botId]));
  const pages = useStore(useCallback((s) => s.pagesByBot[botId] ?? EMPTY_PAGES, [botId]));
  const pendingPrompt = useStore(useCallback((s) => s.pendingPromptByBot[botId] ?? null, [botId]));
  const pendingFiles = useStore(useCallback((s) => s.pendingFilesByBot[botId], [botId]));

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
  const followRef = useRef<Follower | null>(null);
  /** The oldest turn on the page and where it was, kept while older ones load above it. */
  const anchorRef = useRef<{ id: string; top: number } | null>(null);
  const swipeStartRef = useRef<{ x: number; y: number } | null>(null);
  const fillDraftRef = useRef<((next: string) => void) | null>(null);

  useLayoutEffect(() => {
    if (!scrollRef.current || !columnRef.current) return;
    const follower = followEnd(scrollRef.current, columnRef.current, prefersReducedMotion);
    followRef.current = follower;
    return () => {
      follower.dispose();
      followRef.current = null;
    };
  }, []);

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
  useLayoutEffect(() => {
    if (lastBot.current === botId) return;
    lastBot.current = botId;
    setOverview(false);
    const room = roomRef.current;
    if (!room || prefersReducedMotion()) return;
    // It leans the way the person went in the list, and what is on it settles a moment later.
    room.animate(
      [{ transform: `perspective(1600px) translate(30px, ${way.dir * 26}px) rotateX(${way.dir * -3}deg) rotateY(-7deg)` }, { transform: "perspective(1600px) translate(0, 0) rotateX(0deg) rotateY(0deg)" }],
      timing(SOFT),
    );
    const parts = [".tm-room-id", ".tm-room-head-actions", ".tm-room-scroll > .tm-room-column", ".tm-composer-dock > .tm-room-column"];
    parts.forEach((part, i) => {
      const el = room.querySelector(part);
      if (el) rise(el, 0, way.dir * (14 + i * 5), i * 22);
    });
  }, [botId]);

  const palette = useMemo(() => botPalette(bot), [bot]);

  const holdPlace = useCallback(() => {
    const first = scrollRef.current?.querySelector<HTMLElement>("[data-session-id]");
    anchorRef.current = first ? { id: first.dataset.sessionId!, top: first.offsetTop } : null;
  }, []);
  const { ids: visibleIds, done: unfolded, unfold } = useUnfold(botId, turnList.ids, focusSessionId !== null, scrollRef, columnRef, holdPlace);
  const hasOlder = turnList.hasOlder && unfolded;
  const { activeSessionId, session: activeWindowSession, frame: windowFrame, hasWindowFrame, windowOpen, watchId } =
    windowInfo;

  // When the bot's window opens or closes, the chat walks over to its new place.
  const layoutRef = useRef<HTMLDivElement>(null);
  useShuffle(layoutRef, String(windowOpen), { first: false, from: [44, 0] });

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

  const botIdRef = useRef(botId);
  botIdRef.current = botId;
  useEffect(() => () => {
    store.leaveRoom(botIdRef.current);
  }, []);

  useEffect(() => {
    setOpenPage(null);
    setTalking(false);
  }, [botId]);

  useEffect(() => {
    if (!talkAsked) return;
    setTalking((on) => !on);
    onTalkTaken();
  }, [talkAsked, onTalkTaken]);

  useEffect(() => {
    void store.loadRoom(botId);
  }, [botId]);

  useEffect(() => {
    if (!focusPageId) return;
    const hit = pages.find((p) => p.id === focusPageId);
    if (hit) setOpenPage(hit);
  }, [focusPageId, pages]);

  const loadOlder = useCallback(() => {
    holdPlace();
    void store.loadOlderTurns(botId);
  }, [botId, holdPlace]);

  // Load older turns automatically when scrolling near top of transcript.
  useEffect(() => {
    const sentinel = topSentinelRef.current;
    const scroller = scrollRef.current;
    if (!sentinel || !scroller || !hasOlder) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting) && !loadingOlder) loadOlder();
      },
      { root: scroller, rootMargin: "120px 0px 0px 0px" },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [botId, hasOlder, loadingOlder, loadOlder]);

  // Older turns go in above. What the person was reading stays put, before anything is painted.
  const firstId = visibleIds[0] ?? null;
  useLayoutEffect(() => {
    const anchor = anchorRef.current;
    const scroller = scrollRef.current;
    if (!anchor || !scroller || anchor.id === firstId) return;
    anchorRef.current = null;
    const el = scroller.querySelector<HTMLElement>(`[data-session-id="${CSS.escape(anchor.id)}"]`);
    if (el && el.offsetTop > anchor.top) followRef.current?.shift(el.offsetTop - anchor.top);
  }, [firstId]);

  // Scroll to requested turn (even if older than the initial page) and briefly mark it.
  // If the turn is gone, open the room normally at the latest turn.
  useEffect(() => {
    if (!focusSessionId) return;
    if (!ready) return;
    let cancelled = false;
    followRef.current?.release();
    void store.ensureSessionLoaded(botId, focusSessionId).then((found) => {
      if (cancelled) return;
      if (!found) {
        followRef.current?.toEnd(true);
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
            followRef.current?.toEnd(true);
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
  /** The turn at the very end keeps its questions. Those of any other turn are asked below everything. */
  const endId = pendingPrompt || queuedCount > 0 ? null : latestId;
  const trailingCards = useRoomStore(
    useCallback((s) => selectTrailingCards(s, botId, endId), [botId, endId]),
    sameRefArray,
  );
  const trailingAsks = useRoomStore(
    useCallback((s) => selectTrailingAsks(s, botId, endId), [botId, endId]),
    sameRefArray,
  );
  const flown = useRef(pendingPrompt);
  useLayoutEffect(() => {
    const was = flown.current;
    flown.current = pendingPrompt;
    const [column, scroller, box] = [columnRef.current, scrollRef.current, composerRef.current];
    if (!pendingPrompt || was || !column || !scroller || !box) return;
    const turn = column.querySelector<HTMLElement>('[data-testid="pending-turn"] .tm-user-turn');
    if (turn) flySent(turn, box, column, scroller, ".tm-user-turn");
  }, [pendingPrompt, composerRef]);

  const shownBot = useRef<string | null>(null);
  const wroteRef = useRef({ focusSessionId, pendingPrompt, queuedCount });
  useEffect(() => {
    const was = wroteRef.current;
    wroteRef.current = { focusSessionId, pendingPrompt, queuedCount };
    // On an older turn, stay there until the person writes something.
    const wrote = was.focusSessionId === focusSessionId && ((pendingPrompt && pendingPrompt !== was.pendingPrompt) || queuedCount > was.queuedCount);
    if (focusSessionId && !wrote) return;
    followRef.current?.toEnd(shownBot.current !== botId);
    shownBot.current = botId;
  }, [botId, latestId, pendingPrompt, queuedCount, focusSessionId]);

  const jumpToSession = useCallback(
    (sessionId: string) => {
      followRef.current?.release();
      unfold();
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
    [botId, markTurn, unfold],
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

  const welcome = (
    <>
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
    </>
  );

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
      ref={layoutRef}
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
                {bot?.builtin ? <FirstRun botId={bot.id} botName={bot.name}>{welcome}</FirstRun> : welcome}
              </div>
            ) : (
              <div className="tm-transcript" role="log" aria-label="Conversation">
                {hasOlder && (
                  <div ref={topSentinelRef} className="tm-older-row">
                    <button
                      type="button"
                      className="tm-btn-text"
                      disabled={loadingOlder}
                      onClick={loadOlder}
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
                    atEnd={sessionId === endId}
                  />
                ))}

                {pendingPrompt && (
                  <div className="tm-turn is-active" data-testid="pending-turn">
                    <div className="tm-user-turn">
                      <SentFiles ids={pendingFiles} />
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
                      <SentFiles ids={q.attachmentIds} />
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

                {trailingAsks.map((s) => s.handoff && <HandoffAsk key={s.id} sessionId={s.id} handoff={s.handoff} />)}
                {trailingCards.map((card) => (
                  <CardAsk key={card.id} botId={botId} card={card} />
                ))}
                {/* Asked once there is something worth keeping, and never in the middle of a job. */}
                {bot?.builtin && visibleIds.length >= 3 && !statusInfo.runningSessionId && !pendingPrompt && <Suspense fallback={null}><AskMemory /></Suspense>}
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
              afk={Boolean(bot?.afk)}
              runningSessionId={statusInfo.runningSessionId}
              workAbove={statusInfo.runningSessionId !== null && latestId !== statusInfo.runningSessionId}
              onShowWork={jumpToSession}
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
          onClose={NOOP}
        />
      )}
    </div>
  );
}
