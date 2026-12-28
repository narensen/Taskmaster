import { memo, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { Activity, CalendarClock, Check, Copy, Flag, Lightbulb, Repeat2, Square } from "lucide-react";
import type { BotAside, BotMessageRow, ComputerSessionSummary } from "../../mobile/src/types";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import { handoffView } from "../../mobile/src/handoff";
import { NextMarkdown } from "../src/next/ui/NextMarkdown";
import { withoutYou } from "../src/next/room/away";
import { formatPosted } from "../src/next/store/humanize";
import { Handoff } from "./Handoff";
import { Report } from "./Report";
import { host } from "./embedded";
import { touch } from "./feel";
import { statusWord, type Act } from "./model";

// One subscription per open chat. A partial reply only invalidates its own
// turn, even when the command acknowledgement arrives after the first words.
export function replyStore() {
  const rows = new Map<string, BotMessageRow>();
  const listeners = new Map<string, () => void>();
  return {
    receive(row: BotMessageRow) {
      if (row.role !== "assistant" || row.message_key !== row.session_id + ":reply") return;
      const prev = rows.get(row.session_id);
      if (prev && prev.via !== "local-stream" && row.via === "local-stream") return;
      if (rows.size >= 32 && !prev) rows.delete(rows.keys().next().value!);
      rows.set(row.session_id, row);
      listeners.get(row.session_id)?.();
    },
    subscribe(id: string, notify: () => void) {
      listeners.set(id, notify);
      return () => { listeners.delete(id); };
    },
    read: (id: string) => rows.get(id),
  };
}

const WATCH_MS = 2500;

/** The whole of a turn. A direct connection lists turns without their words, so those are asked for:
 * once for a turn that has ended, and every 2.5 s for the one that runs in the open chat. */
function useWhole(client: TaskmasterClient, s: ComputerSessionSummary, nudge: number): ComputerSessionSummary {
  const [whole, setWhole] = useState<ComputerSessionSummary>();
  const bare = s.job === undefined && s.final_reply === undefined;
  const running = s.status === "running";
  useEffect(() => {
    if (!bare || s.id.startsWith("pending-")) return;
    let alive = true;
    let timer = 0;
    let misses = 0;
    const load = async () => {
      if (!document.hidden) {
        try {
          const got = await client.getComputerSession(s.id);
          misses = 0;
          if (alive) setWhole(got);
          if (got.status !== "running") return;
        } catch {
          if (++misses > 3) return;
        }
      }
      if (alive && (running || misses)) timer = window.setTimeout(() => void load(), WATCH_MS);
    };
    void load();
    return () => { alive = false; clearTimeout(timer); };
  }, [client, s.id, s.status, s.handoff?.id, bare, running, nudge]);
  return bare && whole?.id === s.id ? { ...s, ...whole } : s;
}

export interface Said { session: string; text: string; say?: string; at: number }

const clock = (ts: number) => new Date(ts * 1000).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });

/** What was said while the work went on, in the order it was said. */
function Between({ s, said }: { s: ComputerSessionSummary; said: Said[] }) {
  const lines: { at: number; you?: string; bot?: string }[] = [
    ...(s.job?.said ?? []).map((m) => ({ at: m.ts, bot: m.text })),
    ...(s.job?.asides ?? []).map((a) => ({ at: a.ts, you: a.question, bot: a.answer })),
    ...(s.job?.steers ?? []).map((n) => ({ at: n.ts, you: n.text, bot: n.state === "later" ? "Next, right after this." : n.state === "next" ? "Taken up in the next turn." : undefined })),
  ].sort((a, b) => a.at - b.at);
  // Shown from the phone's own memory until the computer's copy has it.
  const mine = said.filter((x) => x.session === s.id && !lines.some((l) => l.you?.trim() === x.text));
  if (!lines.length && !mine.length) return null;
  return (
    <div className="ph-between">
      {lines.map((l, i) => (
        <div key={l.at + "-" + i}>
          {l.you && <p className="cloud-msg-user is-small">{l.you}</p>}
          {l.bot && (l.you ? <p className="ph-aside">{l.bot}</p> : <div className="ph-said"><NextMarkdown text={l.bot} /><time>{clock(l.at)}</time></div>)}
        </div>
      ))}
      {mine.map((x) => (
        <div key={x.at}>
          <p className="cloud-msg-user is-small">{x.text}</p>
          {x.say ? <p className="ph-aside">{x.say}</p> : <p className="ph-aside ph-dots" aria-label="Thinking"><i /><i /><i /></p>}
        </div>
      ))}
    </div>
  );
}

export const Turn = memo(function Turn({ replies, turn, said, last, act, client, disabled, again, plan }: {
  replies: ReturnType<typeof replyStore>;
  turn: ComputerSessionSummary;
  said: Said[];
  last: boolean;
  act: Act;
  client: TaskmasterClient;
  disabled: boolean;
  /** Set on the last turn when its work can be asked for once more. */
  again?: () => void;
  plan?: () => void;
}) {
  const [nudge, setNudge] = useState(0);
  const answered = said.filter((x) => x.session === turn.id && x.say).length;
  const s = useWhole(client, turn, nudge + answered);
  const [checking, setChecking] = useState(false);
  const [answer, setAnswer] = useState<BotAside>();
  const [error, setError] = useState("");
  const [copied, setCopied] = useState(false);
  const [forgot, setForgot] = useState<string[]>([]);
  const [reporting, setReporting] = useState(false);
  const updateRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (answer) updateRef.current?.scrollIntoView({ block: "nearest" });
  }, [answer]);
  async function checkProgress() {
    if (checking) return;
    setChecking(true);
    setError("");
    try {
      const result = await client.askComputerSession(s.id, "How is it going?", false);
      setAnswer(result.aside);
      setNudge((n) => n + 1);
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not check progress.");
    } finally {
      setChecking(false);
    }
  }
  const row = useSyncExternalStore((notify) => replies.subscribe(turn.id, notify), () => replies.read(turn.id));
  const steps = s.job?.milestones ?? [];
  const preview = s.status === "running" && !s.final_reply && row?.text.trim() ? row : undefined;
  const live = s.status === "running" && (!preview || preview.via === "local-stream");
  const view = handoffView(s);
  const reply = s.final_reply?.trim() ? s.final_reply : !s.final_reply && s.status === "done" ? row?.text : undefined;
  const fresh = answer && !s.job?.asides?.some((a) => a.ts === answer.ts) ? answer : undefined;
  const goal = s.status === "running" || s.origin === "bot" ? undefined : s.job?.goal;
  const decided = s.status === "running" ? [] : withoutYou(steps);
  const learned = (s.job?.learned ?? []).filter((l) => !forgot.includes(l.id));
  return (
    <article className="cloud-turn" data-status={s.status}>
      {(!s.origin || s.origin === "user") ? <p className="cloud-msg-user">{s.task}</p> : <p className="ph-itself">{s.title || "On its own"} · {formatPosted(s.created_at * 1000)}</p>}
      <div className="cloud-msg-bot">
        <Between s={s} said={said} />
        {preview && <div className="cloud-reply" aria-busy={live}><NextMarkdown text={preview.text} /></div>}
        {preview && live && !steps.length && (
          <button type="button" className="cloud-ghost cloud-stop-reply" disabled={disabled} onClick={() => void act(() => client.cancelComputerSession(s.id), "Stop requested")}>
            <Square size={13} aria-hidden /> Stop reply
          </button>
        )}
        {live && (!preview || steps.length > 0) && (
          <div className="cloud-job">
            <strong className="cloud-job-head">{s.job?.status_line || s.status_line || "Working…"}</strong>
            {steps.length > 0 && <ol>{steps.slice(-4).map((m) => <li key={m.seq}>{m.text}</li>)}</ol>}
            <div className="cloud-actions">
              <button type="button" className="ph-quiet" disabled={disabled || checking} onClick={() => void checkProgress()}>
                <Activity size={15} aria-hidden /> {checking ? "Checking…" : "Check progress"}
              </button>
              <button
                type="button"
                className="ph-quiet"
                disabled={disabled}
                onClick={() => {
                  if (confirm("Stop this task?")) void act(() => client.cancelComputerSession(s.id), "Stop requested");
                }}
              >
                <Square size={13} aria-hidden /> Stop
              </button>
            </div>
          </div>
        )}
        {error && (
          <div className="cloud-error-row" role="alert">
            <p className="cloud-error">{error}</p>
            {s.status === "running" && <button type="button" className="ph-quiet" disabled={disabled || checking} onClick={() => void checkProgress()}>Try again</button>}
          </div>
        )}
        {fresh && <div className="cloud-update" ref={updateRef} role="status"><p className="ph-aside">{fresh.answer}</p></div>}
        {view && <Handoff s={s} act={act} client={client} disabled={disabled} />}
        {reply && <div className="cloud-reply"><NextMarkdown text={reply} /></div>}
        {s.error && <p className="cloud-error" role="alert">{s.error}</p>}
        {goal && (
          <p className="ph-goal" data-met={goal.met || undefined}>
            {goal.met ? <Check size={16} aria-hidden /> : <Flag size={15} aria-hidden />}
            <span>{goal.met ? "It says the goal is reached." : `It says the goal is not reached${goal.note ? `: ${goal.note}` : "."}`}</span>
          </p>
        )}
        {decided.length > 0 && (
          <details className="ph-decided">
            <summary>Decided {decided.length === 1 ? "one thing" : `${decided.length} things`} without you</summary>
            <ul>{decided.map((text, i) => <li key={i + text}>{text}</li>)}</ul>
          </details>
        )}
        {learned.map((l) => (
          <p key={l.id} className="ph-learned">
            <Lightbulb size={15} aria-hidden />
            <span>Kept for next time: {l.text}</span>
            <button
              type="button"
              className="ph-quiet"
              disabled={disabled}
              onClick={() => void act(() => client.forgetLesson(l.id), "Forgotten").then((ok) => { if (ok) setForgot((f) => [...f, l.id]); })}
            >
              Forget
            </button>
          </p>
        ))}
        {!live && !preview && !view && !reply && !s.error && <p className="cloud-muted">{statusWord(s)}.</p>}
        {!last && !live && reply && host?.reports && (
          <button type="button" className="ph-quiet ph-flag" aria-label="Report this reply" onClick={() => setReporting(true)}><Flag size={14} aria-hidden /></button>
        )}
        {reporting && reply && <Report text={reply} close={() => setReporting(false)} />}
        {last && !live && reply && (
          <div className="ph-after">
            <button
              type="button"
              className="ph-quiet"
              onClick={() => {
                touch("tick");
                void navigator.clipboard?.writeText(reply).then(() => {
                  setCopied(true);
                  setTimeout(() => setCopied(false), 1600);
                }, () => undefined);
              }}
            >
              {copied ? <Check size={14} aria-hidden /> : <Copy size={14} aria-hidden />} {copied ? "Copied" : "Copy"}
            </button>
            {again && <button type="button" className="ph-quiet" disabled={disabled} onClick={again}><Repeat2 size={15} aria-hidden /> Do it again</button>}
            {plan && <button type="button" className="ph-quiet" onClick={plan}><CalendarClock size={14} aria-hidden /> Make it a routine</button>}
            {host?.reports && <button type="button" className="ph-quiet" onClick={() => setReporting(true)}><Flag size={14} aria-hidden /> Report</button>}
          </div>
        )}
      </div>
    </article>
  );
});
