import { Select } from "../ui/Select";
import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { ArrowLeft, ArrowUpRight, ExternalLink, Pause, Play, Trash2, X } from "lucide-react";
import type { Bot, ComputerRoutine, FollowUp } from "../../api";
import { useShuffle } from "../motion/move";
import { store, useStore } from "../store/clientStore";
import {
  followUpPlace,
  followUpTitle,
  followUpUntil,
  formatCheckedAgo,
  formatNextTime,
  humanizeSchedule,
  plainPreview,
  waitKindLabel,
  waitStatusLabel,
} from "../store/humanize";
import { go } from "../store/router";
import { DEFAULT_BOT_ID, normalizeBotId, selectBotMap, selectBotName } from "../store/selectors";
import type { ComputerWait } from "../store/types";
import { isOpenWait, waitLink } from "../store/waitsApi";
import { BotMark } from "../ui/BotMark";
import "./promises.css";

function lastResultLabel(status?: string | null): string | null {
  if (!status) return null;
  const s = status.toLowerCase();
  if (s === "done" || s === "ok" || s === "completed" || s === "success") return "Last: finished";
  if (s === "failed" || s === "error") return "Last: stopped with an error";
  if (s === "cancelled" || s === "stopped") return "Last: stopped";
  if (s === "running") return "Running now";
  return `Last: ${status}`;
}

function FollowUpRow({
  routine,
  followUp,
  bot,
  botName,
  focused,
}: {
  routine: ComputerRoutine;
  followUp: FollowUp;
  bot: Bot | null;
  botName: string;
  focused: boolean;
}) {
  const busy = useStore((s) => Boolean(s.busyAction[`routine:del:${routine.id}`]));
  const waiting = routine.enabled;
  const paused = Boolean(routine.watch?.backoff?.paused_reason);
  const who = followUp.who?.trim() || "a reply";
  const until = followUpUntil(followUp);
  const facts = waiting
    ? [
        followUpPlace(followUp),
        paused ? "Paused after repeated failures" : routine.next_run_at && `Looks again ${formatNextTime(routine.next_run_at)}`,
        until && `Stops ${until}`,
      ]
    : ["No longer looking"];
  return (
    <li
      className={`tm-promise-row ${focused ? "is-focused" : ""} ${waiting ? "" : "is-paused"}`}
      data-routine-id={routine.id}
      data-testid={`promise-${routine.id}`}
    >
      <div className="tm-promise-main">
        <div className="tm-promise-head">
          <BotMark bot={bot} deleted={!bot} state={waiting && !paused ? "waiting" : "stopped"} size={20} />
          <span className="tm-promise-name">{followUpTitle(followUp, !waiting)}</span>
          <span className="tm-promise-owner">{botName}</span>
        </div>
        <ul className="tm-promise-meta is-facts tm-tabular">
          {facts.filter(Boolean).map((fact) => <li key={String(fact)}>{fact}</li>)}
        </ul>
      </div>
      <div className="tm-promise-actions">
        <button
          type="button"
          className="tm-btn-text"
          disabled={busy}
          aria-label={waiting ? `Stop waiting for ${who}` : `Remove ${followUpTitle(followUp, true)}`}
          onClick={async () => {
            if ((await store.deleteRoutine(routine.id)) && waiting) store.pushNotice(`Stopped waiting for ${who}.`);
          }}
        >
          <X size={13} aria-hidden />
          <span>{waiting ? (busy ? "Stopping…" : "Stop waiting") : "Remove"}</span>
        </button>
      </div>
    </li>
  );
}

function WaitRow({
  wait,
  bot,
  botName,
  onOpenTurn,
}: {
  wait: ComputerWait;
  bot: Bot | null;
  botName: string;
  onOpenTurn: (botId: string, sessionId: string) => void;
}) {
  const busy = useStore((s) => Boolean(s.busyAction[`wait:${wait.id}`]));
  const open = isOpenWait(wait);
  const title = plainPreview(wait.title || waitKindLabel(wait.kind), 100);
  const outcome = wait.outcome?.trim() ? plainPreview(wait.outcome, 240) : null;
  const statusLine = waitStatusLabel(wait);
  const checkedText =
    open && wait.status !== "unreachable" && wait.last_checked_at
      ? `Checked ${formatCheckedAgo(wait.last_checked_at)}`
      : null;
  const deadlineText =
    open && wait.deadline
      ? `Stops ${formatNextTime(new Date(wait.deadline * 1000).toISOString())}`
      : null;
  const markState =
    wait.status === "waiting" || wait.status === "needs_you"
      ? "waiting"
      : wait.status === "finished"
        ? "rest"
        : "stopped";
  const link = waitLink(wait);
  const externalLink = Boolean(link && /^https?:\/\//i.test(link));

  return (
    <li
      className={`tm-promise-row ${open ? "" : "is-paused"}`}
      data-wait-id={wait.id}
      data-testid={`promise-wait-${wait.id}`}
    >
      <div className="tm-promise-main">
        <div className="tm-promise-head">
          <BotMark bot={bot} deleted={!bot} state={markState} size={20} />
          <span className="tm-promise-name">{title}</span>
          <span className="tm-promise-owner">{botName}</span>
        </div>

        {outcome && <p className="tm-promise-desc">{outcome}</p>}

        <div className="tm-promise-meta tm-tabular">
          <span>{statusLine}</span>
          {checkedText && (
            <>
              <span>·</span>
              <span>{checkedText}</span>
            </>
          )}
          {deadlineText && (
            <>
              <span>·</span>
              <span>{deadlineText}</span>
            </>
          )}
          {link && (
            <>
              <span>·</span>
              {link.startsWith("/") ? (
                <button type="button" className="tm-inline-link" onClick={() => go(link)}>
                  Open <ExternalLink size={12} aria-hidden />
                </button>
              ) : (
                <a
                  className="tm-inline-link"
                  href={link}
                  target={externalLink ? "_blank" : undefined}
                  rel={externalLink ? "noreferrer" : undefined}
                >
                  Open <ExternalLink size={12} aria-hidden />
                </a>
              )}
            </>
          )}
          {wait.session_id && bot && (
            <>
              <span>·</span>
              <button
                type="button"
                className="tm-inline-link"
                onClick={() => onOpenTurn(normalizeBotId(wait.bot_id), wait.session_id!)}
              >
                Open turn <ArrowUpRight size={12} aria-hidden />
              </button>
            </>
          )}
        </div>
      </div>

      {open && (
        <div className="tm-promise-actions">
          <button
            type="button"
            className="tm-btn-text"
            disabled={busy}
            aria-label={`Stop watching ${title}`}
            onClick={() => void store.cancelWait(wait.id)}
          >
            <X size={13} aria-hidden />
            <span>{busy ? "Stopping…" : "Stop"}</span>
          </button>
        </div>
      )}
    </li>
  );
}

export function PromisesPage({
  focusRoutineId,
  onMobileBack,
}: {
  focusRoutineId: string | null;
  onMobileBack: () => void;
}) {
  const ready = useStore((s) => s.ready);
  const bots = useStore((s) => s.bots);
  const defaultBotId = useStore((s) => s.defaultBotId);
  const routines = useStore((s) => s.routines);
  const waits = useStore((s) => s.waits);
  const busyAction = useStore((s) => s.busyAction);
  const botMap = useMemo(() => selectBotMap(bots), [bots]);

  const [sentence, setSentence] = useState("");
  const [targetBotId, setTargetBotId] = useState(defaultBotId || DEFAULT_BOT_ID);
  const [submitting, setSubmitting] = useState(false);
  const [sentNote, setSentNote] = useState<{ botId: string; botName: string } | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);

  useEffect(() => {
    void store.refreshRoutines();
    void store.refreshWaits();
  }, []);

  useEffect(() => {
    if (!focusRoutineId) return;
    requestAnimationFrame(() => {
      document.querySelector(`[data-routine-id="${CSS.escape(focusRoutineId)}"]`)?.scrollIntoView({
        behavior: "smooth",
        block: "center",
      });
    });
  }, [focusRoutineId, routines.length]);

  const openWaits = useMemo(() => waits.filter(isOpenWait).sort((a, b) => b.created_at - a.created_at), [waits]);
  const settledWaits = useMemo(() => waits.filter((w) => !isOpenWait(w)).sort((a, b) => b.created_at - a.created_at), [waits]);

  const activeRoutineCount = useMemo(
    () => routines.filter((r) => r.enabled && !r.watch?.backoff?.paused_reason).length,
    [routines],
  );
  const list = useRef<HTMLUListElement>(null);
  useShuffle(list, [...openWaits, ...routines].map((x) => x.id).join(), { out: { transform: "translateX(70px) scale(0.94)", opacity: 0 } });
  const activeCount = activeRoutineCount + openWaits.length;

  const endedCount = useMemo(() => routines.filter((r) => r.follow_up && !r.enabled).length, [routines]);
  const pausedCount = routines.length - activeRoutineCount - endedCount;
  const totalItems = routines.length + waits.length;

  const onCreate = async (e: FormEvent) => {
    e.preventDefault();
    const text = sentence.trim();
    if (!text || submitting) return;
    setSubmitting(true);
    const id = normalizeBotId(targetBotId);
    const ok = await store.sendMessage(id, text);
    setSubmitting(false);
    if (ok) {
      setSentence("");
      setSentNote({ botId: id, botName: selectBotName(botMap, id, ready) });
      window.setTimeout(() => void store.refreshRoutines(), 2000);
    }
  };

  const openBotRoom = (botId: string, sessionId?: string | null) => {
    const base = botId === DEFAULT_BOT_ID ? "/" : `/bot/${encodeURIComponent(botId)}`;
    go(sessionId ? `${base}?turn=${encodeURIComponent(sessionId)}` : base);
  };

  return (
    <section className="tm-page" aria-label="Promises" data-testid="promises-page">
      <header className="tm-page-head">
        <div className="tm-page-head-inner">
          <button
            type="button"
            className="tm-icon-btn tm-mobile-back"
            aria-label="Back to bots"
            onClick={onMobileBack}
          >
            <ArrowLeft size={18} strokeWidth={1.7} aria-hidden />
          </button>
          <div className="tm-page-titles">
            <h1>Promises</h1>
            <p className="tm-page-sub">
              {totalItems === 0
                ? "Follow-ups, routines and watches your bots keep."
                : pausedCount === 0 ? `${activeCount} running.` : `${activeCount} running, ${pausedCount} paused.`}
            </p>
          </div>
        </div>
      </header>

      <div className="tm-page-scroll">
        <div className="tm-page-column">
          <form className="tm-promise-create" onSubmit={onCreate} data-testid="promise-create-form">
            <label htmlFor="tm-promise-sentence" className="tm-promise-label">
              Add a promise in one sentence
            </label>
            <div className="tm-promise-bar">
              <input
                id="tm-promise-sentence"
                className="tm-input"
                value={sentence}
                onChange={(e) => setSentence(e.target.value)}
                placeholder="Check the build every weekday at 09:00 and tell me if anything fails"
                disabled={submitting}
              />
              {bots.length > 1 && (
                <Select
                  className="tm-select tm-promise-bot-pick"
                  aria-label="Bot to keep this promise"
                  value={targetBotId}
                  onChange={setTargetBotId}
                  disabled={submitting}
                  options={bots.map((b) => ({ value: b.id, label: b.name }))}
                />
              )}
              <button type="submit" className="tm-btn-accent" disabled={submitting || !sentence.trim()}>
                {submitting ? "Sending…" : "Add"}
              </button>
            </div>
            {sentNote && (
              <p className="tm-promise-sent" role="status">
                Sent to {sentNote.botName}.{" "}
                <button
                  type="button"
                  className="tm-inline-link"
                  onClick={() => openBotRoom(sentNote.botId)}
                >
                  Open room
                </button>
              </p>
            )}
          </form>

          {totalItems === 0 ? (
            <div className="tm-page-empty" data-testid="promises-empty">
              <p>No promises scheduled yet.</p>
              <p className="tm-page-empty-sub">
                Write a sentence above, or tell any bot in its room when to check back.
              </p>
            </div>
          ) : (
            <ul ref={list} className="tm-promises-list" data-testid="promises-list">
              {openWaits.map((w) => {
                const botId = normalizeBotId(w.bot_id);
                return (
                  <WaitRow
                    key={`wait:${w.id}`}
                    wait={w}
                    bot={botMap.get(botId) ?? null}
                    botName={selectBotName(botMap, botId, ready)}
                    onOpenTurn={openBotRoom}
                  />
                );
              })}

              {routines.map((r) => {
                const botId = normalizeBotId(r.bot_id);
                const bot = botMap.get(botId) ?? null;
                const botName = selectBotName(botMap, botId, ready);
                const active = r.enabled && !r.watch?.backoff?.paused_reason;
                const nextText = r.watch?.backoff?.paused_reason
                  ? "Paused after repeated failures"
                  : !r.enabled
                    ? r.kind === "once" && r.run_count > 0
                      ? "Finished"
                      : "Paused"
                    : r.next_run_at
                      ? `Next ${formatNextTime(r.next_run_at)}`
                      : humanizeSchedule(r);
                const lastText = lastResultLabel(r.last_status);
                const isFocused = focusRoutineId === r.id;

                if (r.follow_up) {
                  return <FollowUpRow key={r.id} routine={r} followUp={r.follow_up} bot={bot} botName={botName} focused={isFocused} />;
                }

                return (
                  <li
                    key={r.id}
                    className={`tm-promise-row ${isFocused ? "is-focused" : ""} ${!active ? "is-paused" : ""}`}
                    data-routine-id={r.id}
                    data-testid={`promise-${r.id}`}
                  >
                    <div className="tm-promise-main">
                      <div className="tm-promise-head">
                        <BotMark bot={bot} deleted={!bot} state={active ? "asleep" : "stopped"} size={20} />
                        <span className="tm-promise-name">{r.name || "Scheduled promise"}</span>
                        <span className="tm-promise-owner">{botName}</span>
                      </div>

                      {r.prompt && r.prompt.trim() !== r.name.trim() && (
                        <p className="tm-promise-desc">{plainPreview(r.prompt, 240)}</p>
                      )}

                      <div className="tm-promise-meta tm-tabular">
                        <span>{humanizeSchedule(r)}</span>
                        <span>·</span>
                        <span>{nextText}</span>
                        {lastText && (
                          <>
                            <span>·</span>
                            <span>{lastText}</span>
                          </>
                        )}
                        {r.last_run_id && bot && (
                          <>
                            <span>·</span>
                            <button
                              type="button"
                              className="tm-inline-link"
                              onClick={() => openBotRoom(botId, r.last_run_id)}
                            >
                              Open result <ArrowUpRight size={12} aria-hidden />
                            </button>
                          </>
                        )}
                      </div>
                    </div>

                    <div className="tm-promise-actions">
                      <button
                        type="button"
                        className="tm-btn-text"
                        disabled={Boolean(busyAction[`routine:${r.id}`])}
                        onClick={() => void store.toggleRoutine(r.id, !active)}
                      >
                        {active ? <Pause size={13} aria-hidden /> : <Play size={13} aria-hidden />}
                        <span>{active ? "Pause" : "Resume"}</span>
                      </button>

                      <button
                        type="button"
                        className="tm-btn-text"
                        disabled={Boolean(busyAction[`routine:run:${r.id}`])}
                        onClick={() => void store.runRoutineNow(r.id)}
                      >
                        <span>{busyAction[`routine:run:${r.id}`] ? "Starting…" : "Run now"}</span>
                      </button>

                      {confirmDeleteId === r.id ? (
                        <span className="tm-promise-confirm">
                          <button
                            type="button"
                            className="tm-btn-text is-danger"
                            disabled={Boolean(busyAction[`routine:del:${r.id}`])}
                            onClick={async () => {
                              await store.deleteRoutine(r.id);
                              setConfirmDeleteId(null);
                            }}
                          >
                            Confirm delete
                          </button>
                          <button
                            type="button"
                            className="tm-btn-text"
                            onClick={() => setConfirmDeleteId(null)}
                          >
                            Cancel
                          </button>
                        </span>
                      ) : (
                        <button
                          type="button"
                          className="tm-icon-btn"
                          aria-label={`Delete ${r.name}`}
                          onClick={() => setConfirmDeleteId(r.id)}
                        >
                          <Trash2 size={14} strokeWidth={1.7} aria-hidden />
                        </button>
                      )}
                    </div>
                  </li>
                );
              })}

              {settledWaits.map((w) => {
                const botId = normalizeBotId(w.bot_id);
                return (
                  <WaitRow
                    key={`wait:${w.id}`}
                    wait={w}
                    bot={botMap.get(botId) ?? null}
                    botName={selectBotName(botMap, botId, ready)}
                    onOpenTurn={openBotRoom}
                  />
                );
              })}
            </ul>
          )}
        </div>
      </div>
    </section>
  );
}
