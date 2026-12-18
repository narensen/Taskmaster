import { useMemo, useRef, useState } from "react";
import { ArrowUpRight, Search } from "lucide-react";
import type { ComputerSessionSummary } from "../api";
import { outcome, sessionLink } from "../botActivity";
import { ago } from "../format";
import { Link } from "../router";

const filters = ["All runs", "Needs you", "Working", "Paused", "Unverified", "Failed", "Completed", "Stopped"];
const PAGE_SIZE = 30;

function detail(s: ComputerSessionSummary) {
  if (s.status === "needs_human" || s.status === "paused") return s.status_line;
  if (s.status === "running" || s.status === "cancelled") return s.latest_milestone;
  if (outcome(s) === "Failed") return s.error;
  const note = s.verification?.note;
  return note === "Completed without desktop mutations." ? null : note;
}

export function BotHistory({ sessions }: { sessions: ComputerSessionSummary[] }) {
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState(filters[0]);
  const [limit, setLimit] = useState(PAGE_SIZE);
  const searchRef = useRef<HTMLInputElement>(null);
  // Six refreshes/minute × retained summaries. Index once per changed list,
  // then filter locally and mount just the first page until requested.
  const rows = useMemo(() => sessions.map(s => {
    const name = s.bot_name || s.bot_id || "Taskmaster";
    const note = detail(s);
    const status = outcome(s);
    return { s, name, note, status, search: [name, s.task, note, status].filter(Boolean).join(" ").toLowerCase() };
  }), [sessions]);
  const needle = query.trim().toLowerCase();
  const matches = useMemo(
    () => rows.filter(r => (filter === filters[0] || filter === r.status) && r.search.includes(needle)),
    [rows, filter, needle],
  );
  const clearFilters = () => {
    setQuery("");
    setFilter(filters[0]);
    setLimit(PAGE_SIZE);
    searchRef.current?.focus();
  };
  return (
    <section className="bot-history" aria-label="Run history">
      {sessions.length > 0 && (
        <div className="history-controls">
          <label className="bot-directory-search">
            <Search size={16} aria-hidden />
            <input ref={searchRef} type="search" placeholder="Search goals, bots or results" aria-label="Search runs"
              value={query} onChange={e => { setQuery(e.target.value); setLimit(PAGE_SIZE); }}
              onKeyDown={e => { if (e.key === "Escape" && query) { e.preventDefault(); setQuery(""); setLimit(PAGE_SIZE); } }} />
          </label>
          <select aria-label="Run status" value={filter} onChange={e => { setFilter(e.target.value); setLimit(PAGE_SIZE); }}>
            {filters.map(label => <option key={label}>{label}</option>)}
          </select>
        </div>
      )}
      {!sessions.length ? <p role="status">Your first bot conversation will appear here.</p>
        : !matches.length ? <div className="bot-directory-notice" role="status"><span>No matching runs.</span>
          <button type="button" className="ghost" onClick={clearFilters}>Clear filters</button>
        </div> : <p role="status">{matches.length} {matches.length === 1 ? "run" : "runs"}</p>}
      <div className="history-list">
        {matches.slice(0, limit).map(({ s, name, note, status }) => {
          const date = new Date(s.created_at * 1000);
          return (
            <Link key={s.id} to={sessionLink(s)} className="history-entry">
              <div>
                <div className="history-meta"><strong title={name}>{name}</strong><span className="history-status">{status}</span>
                  <time title={date.toLocaleString()} dateTime={date.toISOString()}>{ago(date.toISOString())}</time>
                </div>
                <div className="history-goal" title={s.task || undefined}>{s.task || "Open conversation"}</div>
                {note && <div className="history-note" title={note}>{note}</div>}
              </div>
              <ArrowUpRight size={17} aria-hidden />
            </Link>
          );
        })}
      </div>
      {matches.length > limit && (
        <button type="button" className="ghost" onClick={() => setLimit(limit + PAGE_SIZE)}>
          Show older runs <span className="muted">({matches.length - limit} remaining)</span>
        </button>
      )}
    </section>
  );
}
