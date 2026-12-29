import { useEffect, useMemo, useRef, useState } from "react";
import { ChevronRight, Play, Search } from "lucide-react";
import type { ComputerRoutine } from "../src/api";
import type { ApprovalItem, ChatHit, ComputerSessionSummary, MobileRoutineSummary, RunSummary } from "../../mobile/src/types";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import { useShuffle } from "../src/next/motion/move";
import { formatNextTime, humanizeSchedule } from "../src/next/store/humanize";
import { Face, moodOf, type Portrait } from "./Face";
import { Handoff } from "./Handoff";
import { MAIN_BOT, ago, botOf, sessionLabel, statusWord, waiting, type Act } from "./model";

type FaceOf = (id: string) => Portrait;
type Open = (bot: string, session?: string) => void;

export function Inbox({ needs, approvals, face, open, act, client, online, busy, t3 }: {
  needs: ComputerSessionSummary[];
  approvals: ApprovalItem[];
  face: FaceOf;
  open: Open;
  act: Act;
  client: TaskmasterClient;
  online: boolean;
  busy: boolean;
  t3: { verified: boolean; words: string; connect?: () => void };
}) {
  const off = !online || busy;
  const list = useRef<HTMLUListElement>(null);
  useShuffle(list, [...needs, ...approvals].map((x) => x.id).join(), { first: false, out: { transform: "translateX(110px) rotate(3deg)", opacity: 0 } });
  return (
    <>
      {!needs.length && !approvals.length && (
        <div className="cloud-hero">
          <Face bot={face(MAIN_BOT)} size={132} state="asleep" />
          <h3>Nothing needs you</h3>
          <p>Questions and approvals from your bots land here.</p>
        </div>
      )}
      <ul ref={list} className="cloud-list">
        {needs.map((s) => {
          const bot = face(botOf(s));
          return (
            <li key={s.id} className="ph-ask">
              <button type="button" className="ph-ask-who" onClick={() => open(bot.id, s.id)} aria-label={"Open conversation with " + bot.name}>
                <Face bot={bot} size={40} state="waiting" />
                <span><strong>{bot.name}</strong><small>{s.title || s.task}</small></span>
                <ChevronRight size={18} aria-hidden />
              </button>
              {s.handoff ? <Handoff s={s} act={act} client={client} disabled={off} /> : <p>{statusWord(s)}.</p>}
            </li>
          );
        })}
        {approvals.map((a) => (
          <li key={a.id} className="ph-ask">
            <small>Wants to use {a.tool}</small>
            <strong>{a.reason}</strong>
            {(a.command || a.paths?.length) && <pre>{a.command || a.paths?.join("\n")}</pre>}
            <div className="cloud-actions">
              <button type="button" className="cloud-primary" disabled={off} onClick={() => void act(() => client.decideApproval(a.id, "allow"), "Allowed")}>Allow</button>
              <button type="button" className="cloud-ghost" disabled={off} onClick={() => void act(() => client.decideApproval(a.id, "deny"), "Denied")}>Deny</button>
            </div>
          </li>
        ))}
      </ul>
      <section className="ph-t3" aria-label="T3 Code">
        <span><strong>T3 Code</strong><small role="status">{t3.words}</small></span>
        {t3.connect && <button type="button" className="cloud-ghost" disabled={off} onClick={t3.connect}>Connect T3 Code</button>}
      </section>
    </>
  );
}

const filters = ["All", "Working", "Waiting", "Done", "Failed"] as const;
const PAGE = 40;

export function History({ client, online, sessions, runs, face, open, cancel, disabled }: {
  client: TaskmasterClient;
  online: boolean;
  sessions: ComputerSessionSummary[];
  runs: RunSummary[];
  face: FaceOf;
  open: Open;
  cancel: (r: RunSummary) => void;
  disabled: boolean;
}) {
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<(typeof filters)[number]>("All");
  const [count, setCount] = useState(PAGE);
  const [found, setFound] = useState<{ q: string; hits: ChatHit[] }>({ q: "", hits: [] });
  const needle = query.trim().toLowerCase();
  // Every chat on the computer, not only what the phone holds. One request per pause in typing.
  useEffect(() => {
    if (needle.length < 3 || !online) return;
    let alive = true;
    const timer = setTimeout(() => {
      client.searchChats(needle).then((hits) => alive && setFound({ q: needle, hits }), () => undefined);
    }, 350);
    return () => { alive = false; clearTimeout(timer); };
  }, [client, needle, online]);
  const shown = useMemo(() => sessions.filter((s) => {
    if (filter === "Working" && statusWord(s) !== "Working") return false;
    if (filter === "Waiting" && !waiting(s)) return false;
    if (filter === "Done" && s.status !== "done") return false;
    if (filter === "Failed" && s.status !== "failed") return false;
    return !needle || [s.title, s.task, s.bot_name, face(botOf(s)).name, s.final_reply, s.error].some((t) => t?.toLowerCase().includes(needle));
  }), [sessions, filter, needle, face]);
  const here = new Set(shown.map((s) => s.id));
  const more = needle && found.q === needle && filter === "All" ? found.hits.filter((h) => !here.has(h.session_id)) : [];
  return (
    <>
      <label className="cloud-search">
        <Search size={17} aria-hidden />
        <input type="search" aria-label="Search history" placeholder="Search every chat" value={query} onChange={(e) => { setQuery(e.target.value); setCount(PAGE); }} />
      </label>
      <div className="cloud-filters" role="group" aria-label="Filter history">
        {filters.map((f) => (
          <button type="button" key={f} className="cloud-chip" aria-pressed={f === filter} onClick={() => { setFilter(f); setCount(PAGE); }}>{f}</button>
        ))}
      </div>
      {!shown.length && !more.length && <p className="cloud-empty">{sessions.length ? "Nothing matches." : "What you ask your bots shows up here."}</p>}
      <ul className="cloud-list">
        {shown.slice(0, count).map((s) => {
          const bot = face(botOf(s));
          return (
            <li key={s.id}>
              <button type="button" className="ph-row" onClick={() => open(bot.id, s.id)}>
                <Face bot={bot} size={38} state={moodOf(s)} />
                <span className="ph-row-copy"><strong>{s.title || s.task}</strong><small>{bot.name} · <span data-status={waiting(s) ? "waiting" : s.status}>{sessionLabel(s)}</span></small></span>
              </button>
            </li>
          );
        })}
      </ul>
      {shown.length > count && <button type="button" className="ph-quiet ph-earlier" onClick={() => setCount((n) => n + PAGE)}>Show more</button>}
      {more.length > 0 && (
        <>
          <h2 className="cloud-section">Said in a chat</h2>
          <ul className="cloud-list">
            {more.map((h) => {
              const bot = face(h.bot_id);
              return (
                <li key={h.session_id}>
                  <button type="button" className="ph-row" onClick={() => open(bot.id, h.session_id)}>
                    <Face bot={bot} size={38} />
                    <span className="ph-row-copy"><strong>{h.snippet}</strong><small>{h.by === "you" ? "You to " + bot.name : bot.name} · {ago(h.at * 1000)}</small></span>
                  </button>
                </li>
              );
            })}
          </ul>
        </>
      )}
      {runs.length > 0 && !needle && (
        <>
          <h2 className="cloud-section">Project runs</h2>
          <ul className="cloud-list">
            {runs.map((r) => (
              <li key={r.id} className="ph-run">
                <span className="ph-row-copy"><strong>{r.prompt_head || r.id}</strong><small>{r.phase} · {r.state}{r.state_reason ? " · " + r.state_reason : ""}</small></span>
                {r.active && <button type="button" className="ph-quiet" disabled={disabled} onClick={() => cancel(r)}>Cancel run</button>}
              </li>
            ))}
          </ul>
        </>
      )}
    </>
  );
}

export function Routines({ routines, loaded, face, act, client, off }: { routines: MobileRoutineSummary[]; loaded: boolean; face: FaceOf; act: Act; client: TaskmasterClient; off: boolean }) {
  // The switch moves at once and goes back if the computer says no.
  const [moved, setMoved] = useState<Record<string, boolean>>({});
  useEffect(() => setMoved({}), [routines]);
  if (!routines.length) {
    return loaded ? (
      <div className="cloud-hero">
        <Face bot={face(MAIN_BOT)} size={132} />
        <h3>No routines yet</h3>
        <p>When a bot does something well, tap “Make it a routine” under its reply.</p>
      </div>
    ) : <p className="cloud-empty">Loading routines…</p>;
  }
  return (
    <ul className="cloud-list">
      {routines.map((r) => {
        const on = moved[r.id] ?? r.enabled;
        const next = on ? formatNextTime(r.next_run_at) : "";
        return (
          <li key={r.id} className="ph-routine" data-on={on || undefined}>
            <Face bot={face(r.bot_id || MAIN_BOT)} size={40} state={on ? "rest" : "asleep"} />
            <span className="ph-row-copy">
              <strong>{r.name}</strong>
              <small>{on ? humanizeSchedule(r as unknown as ComputerRoutine) : "Paused"}{next && " · next " + next}</small>
            </span>
            <button type="button" className="ph-round" aria-label={"Run " + r.name + " now"} disabled={off} onClick={() => void act(() => client.runRoutine(r.id), r.name + " started")}><Play size={17} /></button>
            <button
              type="button" role="switch" className="ph-toggle" aria-checked={on} aria-label={r.name} disabled={off}
              onClick={() => {
                setMoved((m) => ({ ...m, [r.id]: !on }));
                void act(() => client.toggleRoutine(r.id, !on), "").then((ok) => { if (!ok) setMoved((m) => ({ ...m, [r.id]: on })); });
              }}
            ><i className="ph-switch" aria-hidden /></button>
          </li>
        );
      })}
    </ul>
  );
}
