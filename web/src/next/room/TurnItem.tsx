import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { CalendarClock, Check, ChevronRight, Copy, Download, ExternalLink, FileText, Flag, Lightbulb, Play, Repeat2, RotateCcw } from "lucide-react";
import { api, ApiError, type Bot, type BotAside, type ComputerSession, type SessionNotice } from "../../api";
import { store, useStore } from "../store/clientStore";
import {
  catchUpText,
  checkedItems,
  formatClock,
  formatPosted,
  humanizeFailure,
  isBotFirst,
  isNonUserSession,
  isPeerReply,
  isPeerSession,
  nonUserSessionLabel,
  resolvePeerSession,
  unconfirmedNote,
  type CheckState,
} from "../store/humanize";
import { go } from "../store/router";
import { DEFAULT_BOT_ID } from "../store/selectors";
import { CardAsk, HandoffAsk, LimitAsk } from "../ui/AskView";
import { BotMark } from "../ui/BotMark";
import { NextMarkdown } from "../ui/NextMarkdown";
import { askedFor } from "./again";
import { withoutYou } from "./away";
import { CheckedFoot } from "./CheckedFoot";
import { restWhenFar } from "./farTurns";
import { SentFiles } from "./Files";
import { LiveWork, StreamingReply } from "./LiveWork";
import { RoutineForm } from "./RoutineForm";
import { getSessionByIdMap, sameTurnSlice, selectTurnSlice, useRoomStore } from "./roomSelectors";

/** Isolated peer header so non-peer turns never subscribe to the global bots list. */
const PeerDivider = memo(function PeerDivider({
  src,
  createdAt,
}: {
  src: Pick<ComputerSession, "origin" | "title">;
  createdAt?: number;
}) {
  const bots = useStore((s) => s.bots);
  const peerInfo = useMemo(() => resolvePeerSession(src, bots), [src, bots]);
  return (
    <div className="tm-origin-divider" data-testid="peer-divider">
      <span className="tm-origin-line" aria-hidden />
      <span className="tm-origin-label">
        {isPeerReply(src) ? "Reply from " : "Asked by "}
        {peerInfo.peerBot ? (
          <button
            type="button"
            className="tm-peer-link"
            onClick={() => {
              const target = peerInfo.peerBot!.id;
              go(target === DEFAULT_BOT_ID ? "/" : `/bot/${encodeURIComponent(target)}`);
            }}
          >
            {peerInfo.peerName}
          </button>
        ) : (
          peerInfo.peerName
        )}
        {peerInfo.suffix}
        {createdAt ? ` · ${formatClock(createdAt * 1000)}` : ""}
      </span>
      <span className="tm-origin-line" aria-hidden />
    </div>
  );
});

const EMPTY_CHECKS: { text: string; state: CheckState }[] = [];
const EMPTY_NOTICES: SessionNotice[] = [];
const EMPTY_ASIDES: BotAside[] = [];
const EMPTY_SAID: { ts: number; text: string }[] = [];
const EMPTY_LEARNED: { id: string; text: string }[] = [];
const EMPTY_STEERS: NonNullable<NonNullable<ComputerSession["job"]>["steers"]> = [];

function formatBytes(bytes: number): string {
  if (!bytes || bytes < 1024) return `${bytes || 0} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export const TurnItem = memo(function TurnItem({
  botId,
  bot,
  sessionId,
  marked = false,
  atEnd = true,
}: {
  botId: string;
  bot: Bot | null;
  sessionId: string;
  marked?: boolean;
  /** False when something stands below this turn. Its open questions are then asked at the end of the conversation. */
  atEnd?: boolean;
}) {
  const [copied, setCopied] = useState(false);
  const [carryingOn, setCarryingOn] = useState(false);
  const [planning, setPlanning] = useState(false);
  const [sendingAgain, setSendingAgain] = useState(false);

  // Up to ~80 mounted turns × ~6 store updates/sec; one O(1) subscription per turn via WeakMap indexes.
  const { summary, detail, cards, retrying } = useRoomStore(
    useCallback((s) => selectTurnSlice(s, botId, sessionId), [botId, sessionId]),
    sameTurnSlice,
  );

  const turn: ComputerSession | null = detail ?? null;
  const status = turn?.status ?? summary?.status ?? "done";
  const isRunning = status === "running";
  const isSettled = status === "done" || status === "failed" || status === "cancelled" || status === "interrupted";
  const verification = turn?.verification ?? summary?.verification;

  const checks = useMemo(() => {
    if (!isSettled) return EMPTY_CHECKS;
    const list = checkedItems(verification);
    return list.length === 0 ? EMPTY_CHECKS : list;
  }, [isSettled, verification]);

  const turnRef = useRef<HTMLElement>(null);
  const there = Boolean(summary);
  useEffect(() => {
    if (isSettled && there && turnRef.current) return restWhenFar(turnRef.current);
  }, [isSettled, there]);

  // Once per finished turn: at most four O(1) map look-ups among the sessions already loaded.
  const again = useMemo(() => (isSettled && summary ? askedFor(summary, getSessionByIdMap(store.getState().sessions)) : null), [isSettled, summary]);
  const decided = useMemo(() => withoutYou(turn?.job?.milestones), [turn?.job?.milestones]);
  const visibleCards = useMemo(
    () => (atEnd ? cards : cards.filter((c) => c.kind === "result" || c.kind === "team")),
    [atEnd, cards],
  );

  const finalReply = turn?.final_reply ?? "";
  const summaryTaskTrimmed = summary?.task.trim() ?? "";

  const copyReply = useCallback(() => {
    if (!finalReply) return;
    void navigator.clipboard?.writeText(finalReply).then(() => {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    });
  }, [finalReply]);

  const doAgain = useCallback(async () => {
    if (!again || sendingAgain) return;
    if (store.getState().sessions.some((s) => s.bot_id === botId && s.status === "running")) {
      store.pushNotice(`${bot?.name ?? "The bot"} is still working. Try again when that is done.`);
      return;
    }
    setSendingAgain(true);
    try {
      const files = again === summaryTaskTrimmed ? turn?.attachments?.map((a) => a.id) : undefined;
      await store.sendMessage(botId, again, files?.length ? files : undefined);
    } finally {
      setSendingAgain(false);
    }
  }, [again, sendingAgain, botId, bot?.name, summaryTaskTrimmed, turn?.attachments]);

  const togglePlanning = useCallback(() => setPlanning((v) => !v), []);

  // Keep CheckedFoot's React.memo effective when TurnItem re-renders for unrelated state.
  const replyFootActions = useMemo(
    () => (
      <>
        <button
          type="button"
          className="tm-btn-text tm-reply-copy"
          aria-label="Copy reply"
          onClick={copyReply}
        >
          {copied ? <Check size={12} aria-hidden /> : <Copy size={12} aria-hidden />}
          <span>{copied ? "Copied" : "Copy"}</span>
        </button>
        {again && (
          <>
            <button
              type="button"
              className="tm-btn-text tm-reply-copy"
              disabled={sendingAgain}
              data-tip={again === summaryTaskTrimmed ? undefined : again.slice(0, 90)}
              onClick={() => void doAgain()}
              data-testid="do-again"
            >
              <Repeat2 size={13} aria-hidden />
              <span>Do it again</span>
            </button>
            <button
              type="button"
              className="tm-btn-text tm-reply-copy"
              aria-expanded={planning}
              onClick={togglePlanning}
              data-testid="make-routine"
            >
              <CalendarClock size={12} aria-hidden />
              <span>Make it a routine</span>
            </button>
          </>
        )}
      </>
    ),
    [copied, copyReply, again, sendingAgain, summaryTaskTrimmed, doAgain, planning, togglePlanning],
  );

  if (!summary) return null;

  const src = turn ?? summary;
  const peer = isPeerSession(src);
  const nonUser = isNonUserSession(src);
  const botFirst = isBotFirst(src);
  const notices = turn?.notices ?? summary.notices ?? EMPTY_NOTICES;
  const steers = turn?.job?.steers ?? EMPTY_STEERS;
  const asides = turn?.job?.asides ?? EMPTY_ASIDES;
  const said = turn?.job?.said ?? EMPTY_SAID;
  // An errand for another bot reaches no goal of the person.
  const goal = peer ? null : turn?.job?.goal;
  const learned = turn?.job?.learned ?? EMPTY_LEARNED;
  const unconfirmed = status === "done" ? unconfirmedNote(verification) : null;
  const handoff = turn?.handoff ?? summary.handoff ?? null;
  const limit = turn?.limit ?? summary.limit ?? null;
  const rawError = turn?.error ?? summary.error ?? null;

  const forgetLesson = async (id: string) => {
    try {
      await api.deleteMemory(id);
    } catch (err) {
      // Already gone, for example from Settings.
      if (!(err instanceof ApiError && err.status === 404)) {
        store.pushNotice("Couldn’t forget that. Try again.", "error");
        return;
      }
    }
    await store.fetchSessionDetail(summary.id);
  };

  const carryOn = async () => {
    if (carryingOn) return;
    setCarryingOn(true);
    try {
      // "Carry on" means the last thing said. Older work has to be named.
      const newer = store.getState().sessions.some((s) => s.bot_id === botId && s.id !== sessionId && s.created_at > (summary?.created_at ?? 0));
      const task = summary?.task.split("\n")[0]?.trim().slice(0, 160);
      await store.sendMessage(botId, newer && task ? `Carry on with this: ${task}` : "carry on");
    } finally {
      setCarryingOn(false);
    }
  };

  return (
    <article
      ref={turnRef}
      className={`tm-turn ${isSettled ? "is-settled" : "is-active"} ${botFirst ? "is-bot-first" : ""} ${marked ? "is-marked" : ""}`}
      data-session-id={summary.id}
      data-marked={marked ? "true" : undefined}
      data-testid={`turn-${summary.id}`}
    >
      {botFirst ? (
        <header className="tm-bot-first" data-testid="bot-first">
          <BotMark bot={bot} size={30} />
          <span className="tm-bot-first-title">{nonUserSessionLabel(turn ?? summary)}</span>
          {summary.created_at ? (
            <time className="tm-tabular" dateTime={new Date(summary.created_at * 1000).toISOString()}>
              {formatPosted(summary.created_at * 1000)}
            </time>
          ) : null}
        </header>
      ) : peer ? (
        <PeerDivider src={src} createdAt={summary.created_at} />
      ) : nonUser ? (
        <div className="tm-origin-divider" data-testid="scheduled-divider">
          <span className="tm-origin-line" aria-hidden />
          <span className="tm-origin-label">
            {nonUserSessionLabel(turn ?? summary)}
            {summary.created_at ? ` · ${formatClock(summary.created_at * 1000)}` : ""}
          </span>
          <span className="tm-origin-line" aria-hidden />
        </div>
      ) : (
        <div className="tm-user-turn">
          {turn?.attachments && turn.attachments.length > 0 && (
            <SentFiles files={turn.attachments} />
          )}
          <div className="tm-user-text">{turn?.task ?? summary.task}</div>
        </div>
      )}

      <div className="tm-bot-turn">
        {notices.map((n, idx) => (
          <p key={`${n.at}-${idx}`} className="tm-notice-line" data-testid="session-notice">
            {n.text}
          </p>
        ))}

        {said.map((m, idx) => (
          <div key={`${m.ts}-${idx}`} className="tm-said" data-testid="bot-said">
            <NextMarkdown text={m.text} />
            <time dateTime={new Date(m.ts * 1000).toISOString()}>{formatClock(m.ts * 1000)}</time>
          </div>
        ))}

        {turn && <LiveWork turn={turn} />}

        {(steers.length > 0 || asides.length > 0) && (
          <div className="tm-steers">
            {steers.map((st, idx) => (
              <div key={`${st.ts}-${idx}`} className="tm-steer-line">
                <span className="tm-steer-text">{st.state === "later" ? "Up next" : st.state === "next" ? "Asked for after this" : "You added"}: {st.text}</span>
              </div>
            ))}
            {asides.length > 0 && (
              <details className="tm-asides" data-testid="asides">
                <summary>You talked meanwhile</summary>
                {asides.map((a, idx) => (
                  <div key={`${a.ts}-${idx}`} className="tm-aside">
                    <p className="tm-aside-you">{a.question}</p>
                    <p>{a.answer}</p>
                  </div>
                ))}
              </details>
            )}
          </div>
        )}

        {isRunning && !finalReply && (
          <StreamingReply sessionId={summary.id} fallback={turn?.stream_text} />
        )}

        {finalReply && (
          <div className="tm-reply" data-testid="bot-reply">
            <NextMarkdown text={botFirst ? catchUpText(finalReply) : finalReply} />
            {unconfirmed && <p className="tm-unconfirmed" data-testid="unconfirmed-note">{unconfirmed}</p>}
            <CheckedFoot items={checks}>{replyFootActions}</CheckedFoot>
            {planning && again && (
              <RoutineForm botId={botId} botName={bot?.name ?? "Taskmaster"} task={again} askedAt={summary.created_at} onClose={() => setPlanning(false)} />
            )}
          </div>
        )}
        {isSettled && goal && (
          <p className={`tm-goal ${goal.met ? "is-met" : ""}`} data-testid="goal-verdict">
            {goal.met ? <Check size={14} strokeWidth={2.2} aria-hidden /> : <Flag size={13} strokeWidth={1.9} aria-hidden />}
            <span>{bot?.name ?? "The bot"} says the goal {goal.met ? "is reached." : `is not reached${goal.note ? `: ${goal.note}` : "."}`}</span>
          </p>
        )}
        {isSettled && decided.length > 0 && (
          <details className="tm-asides" data-testid="afk-decided">
            <summary>Decided {decided.length === 1 ? "one thing" : `${decided.length} things`} without you</summary>
            <ul className="tm-decided">
              {decided.map((text, idx) => <li key={`${idx}-${text}`}>{text}</li>)}
            </ul>
          </details>
        )}
        {learned.map((l) => (
          <p key={l.id} className="tm-learned" data-testid="learned">
            <Lightbulb size={14} strokeWidth={1.8} aria-hidden />
            <span>Kept for next time: {l.text}</span>
            <button type="button" className="tm-btn-text" onClick={() => void forgetLesson(l.id)}>Forget</button>
          </p>
        ))}
        {!finalReply && checks.length > 0 && <CheckedFoot items={checks} />}

        {turn?.artifacts && turn.artifacts.length > 0 && (
          <div className="tm-artifacts">
            {turn.artifacts.map((art) => (
              <div key={art.id} className="tm-artifact-row">
                <FileText size={14} strokeWidth={1.7} aria-hidden />
                <span className="tm-artifact-name">{art.filename}</span>
                <span className="tm-artifact-meta tm-tabular">{formatBytes(art.size_bytes)}</span>
                <button
                  type="button"
                  className="tm-btn-text"
                  onClick={() => void api.openComputerDoc(art.id).catch(() => store.pushNotice("Could not open file.", "error"))}
                >
                  <ExternalLink size={12} aria-hidden />
                  <span>Open</span>
                </button>
                <a
                  className="tm-btn-text"
                  href={api.computerDocAssetUrl(art.download_url)}
                  download={art.filename}
                >
                  <Download size={12} aria-hidden />
                  <span>Download</span>
                </a>
              </div>
            ))}
          </div>
        )}

        {status === "needs_human" && handoff && (atEnd
          ? <HandoffAsk sessionId={summary.id} handoff={handoff} />
          : <p className="tm-notice-line">Waiting for your answer below.</p>
        )}

        {status === "paused" && (
          <LimitAsk botId={botId} session={turn ?? summary} />
        )}

        {status === "interrupted" && (
          <div className="tm-ask" role="status" data-testid={`turn-interrupted-${summary.id}`}>
            <div className="tm-ask-title">Interrupted before finishing.</div>
            {!finalReply && <p className="tm-ask-body">This work stopped part way. The bot can pick it up again.</p>}
            <div className="tm-ask-actions">
              <button
                type="button"
                className="tm-btn-accent"
                disabled={carryingOn}
                onClick={() => void carryOn()}
              >
                <Play size={13} strokeWidth={1.8} aria-hidden />
                <span>{carryingOn ? "Sending…" : "Carry on"}</span>
              </button>
            </div>
          </div>
        )}

        {status === "failed" && turn && (
          limit ? (
            <LimitAsk botId={botId} session={turn} />
          ) : (
            <div className="tm-failure" role="status" data-testid="turn-failure">
              <div className="tm-failure-row">
                <p className="tm-failure-text">
                  {humanizeFailure({ limit, error: rawError, verification: turn.verification ?? summary.verification })}
                </p>
                <button
                  type="button"
                  className="tm-btn-subtle"
                  disabled={retrying}
                  onClick={() => void store.retrySession(botId, turn)}
                >
                  <RotateCcw size={13} strokeWidth={1.7} aria-hidden />
                  <span>{retrying ? "Trying…" : "Try again"}</span>
                </button>
              </div>
              {rawError && (
                <details className="tm-failure-details">
                  <summary>
                    <ChevronRight size={13} className="tm-chev" aria-hidden />
                    <span>Details</span>
                  </summary>
                  <pre className="tm-failure-raw tm-mono">{rawError}</pre>
                </details>
              )}
            </div>
          )
        )}

        {status === "cancelled" && !finalReply && (
          <p className="tm-notice-line">Stopped before finishing.</p>
        )}

        {visibleCards.map((card) => (
          <CardAsk key={card.id} botId={botId} card={card} />
        ))}
      </div>
    </article>
  );
});
