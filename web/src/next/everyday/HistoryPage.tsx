import { ArrowLeft, ArrowRight, ChevronRight, FolderInput, Undo2 } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useShuffle } from "../motion/move";
import { store, useStore } from "../store/clientStore";
import { go } from "../store/router";
import { BotMark } from "../ui/BotMark";
import { everyday, problem, type FileChange, type FileCount, type Job, type JobDetail } from "./everydayApi";
import "./everyday.css";

const files = (n: number) => (n === 1 ? "1 file" : `${n} files`);

function dayOf(unix: number): string {
  const at = new Date(unix * 1000);
  const days = Math.round((new Date().setHours(0, 0, 0, 0) - new Date(at).setHours(0, 0, 0, 0)) / 86_400_000);
  if (days === 0) return "Today";
  if (days === 1) return "Yesterday";
  return at.toLocaleDateString(undefined, { weekday: "long", day: "numeric", month: "long", ...(days > 300 && { year: "numeric" }) });
}
const timeOf = (unix: number) => new Date(unix * 1000).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });

function endOf(job: Job): string | null {
  switch (job.status) {
    case "running": return "Working now";
    case "needs_human": return "Needs you";
    case "paused": return "Paused";
    case "failed": return "Stopped with an error";
    case "cancelled": case "interrupted": return "Stopped";
    default: return null;
  }
}

function fileWords(f: FileCount): string | null {
  if (!f.total) return null;
  if (f.undone === f.total) return `${files(f.total)}, put back`;
  return f.undone ? `${files(f.total)}, ${f.undone} put back` : files(f.total);
}

const DID = { made: "Made", changed: "Changed", moved: "Moved", unpacked: "Unpacked" } as const;

function FileRow({ change, busy, onUndo }: { change: FileChange; busy: boolean; onUndo: () => void }) {
  return (
    <li className={change.undone ? "is-undone" : ""}>
      <span className="tm-ed-did">{DID[change.what]}</span>
      <span className="tm-ed-path">
        {change.from && <><span data-tip={change.from}>{change.from}</span><ArrowRight size={12} aria-label="to" /></>}
        <span data-tip={change.path}>{change.path}</span>
        {change.stuck && <small>No way back: {change.stuck.replace(/\.$/, "")}</small>}
      </span>
      {change.undone ? <span className="tm-ed-back">Put back</span> : !change.stuck && <button type="button" className="tm-btn-text" disabled={busy} onClick={onUndo} aria-label={`Put back ${change.path}`}>Undo</button>}
    </li>
  );
}

/** One day. Its jobs come in one after the other and close up when the filter takes some away. */
function Day({ day, jobs, onFiles }: { day: string; jobs: Job[]; onFiles: (id: string, count: FileCount) => void }) {
  const list = useRef<HTMLUListElement>(null);
  useShuffle(list, jobs.map((j) => j.id).join(), { out: { transform: "scale(0.96)", opacity: 0 } });
  return (
    <section className="tm-ed-day">
      <h2>{day}</h2>
      <ul ref={list}>{jobs.map((j) => <JobRow key={j.id} job={j} onFiles={onFiles} />)}</ul>
    </section>
  );
}

function JobRow({ job, onFiles }: { job: Job; onFiles: (id: string, files: FileCount) => void }) {
  const bot = useStore(useCallback((s) => (s.bots.find((b) => b.id === job.bot_id) ?? null), [job.bot_id]));
  const [open, setOpen] = useState(false);
  const [detail, setDetail] = useState<JobDetail | null>(null);
  const [all, setAll] = useState(false);
  const [busy, setBusy] = useState(false);
  const load = useCallback(() => everyday.job(job.id).then(setDetail, () => store.pushNotice("What it did could not be read.", "error")), [job.id]);
  const toggle = () => {
    setOpen(!open);
    if (!open) void load();
  };
  const undo = async (change?: string) => {
    setBusy(true);
    try {
      const told = await everyday.undo(job.id, change);
      onFiles(job.id, told.files);
      const left = told.left.length ? ` ${told.left.length === 1 ? told.left[0] : `${files(told.left.length)} stayed. ${told.left[0]}`}` : "";
      store.pushNotice(told.back ? `${files(told.back)} put back.${left}` : left.trim() || "There was nothing to put back.", told.back ? undefined : "error");
      if (open) await load();
    } catch (e) {
      store.pushNotice(problem(e, "It could not be put back."), "error");
    }
    setBusy(false);
  };
  const end = endOf(job);
  const checked = job.checked.find((c) => c.state === "missing") ?? job.checked.find((c) => c.state === "confirmed");
  const facts = [timeOf(job.at), job.kind === "own" ? "You, without a bot" : job.bot_name, job.origin === "promise" ? "A promise" : job.origin === "bot" ? "Asked by another bot" : null, end, fileWords(job.files)].filter(Boolean);
  const shown = detail && (all ? detail.files : detail.files.slice(0, 12));
  return (
    <li className="tm-ed-job" data-open={open || undefined} data-testid={`history-${job.id}`}>
      <div className="tm-ed-job-head">
        <button type="button" className="tm-ed-job-open" aria-expanded={open} onClick={toggle}>
          {job.kind === "own" ? <span className="tm-ed-own"><FolderInput size={16} aria-hidden /></span> : <BotMark bot={bot} deleted={!bot} size={28} />}
          <span className="tm-ed-job-words">
            <strong>{job.title}</strong>
            <small className={end && job.status === "failed" ? "is-bad" : ""}>{facts.join(" · ")}</small>
          </span>
          <ChevronRight size={15} className="tm-ed-turn" aria-hidden />
        </button>
        {job.files.undoable > 0 && job.status !== "running" && (
          <button type="button" className="tm-btn-subtle" disabled={busy} onClick={() => void undo()} data-testid="history-undo"><Undo2 size={13} aria-hidden /><span>{busy ? "Putting back…" : "Undo"}</span></button>
        )}
      </div>
      {open && detail && (
        <div className="tm-ed-detail">
          {job.error && <p className="tm-problem">{job.error}</p>}
          {checked && <p>{checked.text}</p>}
          {shown && shown.length > 0 && <ul className="tm-ed-files">{shown.map((c) => <FileRow key={c.id} change={c} busy={busy} onUndo={() => void undo(c.id)} />)}</ul>}
          {detail.files.length > 12 && !all && <button type="button" className="tm-btn-text" onClick={() => setAll(true)}>Show all {detail.files.length}</button>}
          {detail.commands.length > 0 && (
            <details>
              <summary>{detail.commands.length === 1 ? "1 command was run" : `${detail.commands.length} commands were run`}. What a command changes cannot be undone here.</summary>
              <ul className="tm-ed-commands">{detail.commands.map((c, i) => <li key={i}><code>{c}</code></li>)}</ul>
            </details>
          )}
          {!detail.files.length && !detail.commands.length && <p className="is-quiet">It changed no files.</p>}
          {job.kind === "job" && bot && <button type="button" className="tm-btn-text" onClick={() => go(`/bot/${encodeURIComponent(bot.id)}?turn=${encodeURIComponent(job.id)}`)}>Open in the chat</button>}
        </div>
      )}
    </li>
  );
}

/** Everything the bots did, and the way back. */
export function HistoryPage({ onMobileBack }: { onMobileBack: () => void }) {
  const [jobs, setJobs] = useState<Job[] | null>(null);
  const [more, setMore] = useState(false);
  const [filter, setFilter] = useState<"all" | "files">("all");
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(async (before?: number) => {
    try {
      const next = await everyday.jobs(before);
      setJobs((was) => (before && was ? [...was, ...next.jobs] : next.jobs));
      setMore(next.more);
      setError(null);
    } catch (e) {
      setError(problem(e, "The history could not be read."));
    }
  }, []);
  useEffect(() => void load(), [load]);
  const onFiles = useCallback((id: string, count: FileCount) => setJobs((all) => all?.map((j) => (j.id === id ? { ...j, files: count } : j)) ?? null), []);
  const days = useMemo(() => {
    const out: { day: string; jobs: Job[] }[] = [];
    for (const job of jobs ?? []) {
      if (filter === "files" && !job.files.total) continue;
      const day = dayOf(job.at);
      if (out.at(-1)?.day === day) out.at(-1)!.jobs.push(job);
      else out.push({ day, jobs: [job] });
    }
    return out;
  }, [jobs, filter]);
  return (
    <section className="tm-page" aria-label="History" data-testid="history-page">
      <header className="tm-page-head">
        <div className="tm-page-head-inner">
          <button type="button" className="tm-icon-btn tm-mobile-back" aria-label="Back to list" onClick={onMobileBack}><ArrowLeft size={16} aria-hidden /></button>
          <div className="tm-page-titles">
            <h1>History</h1>
            <p className="tm-page-sub">Everything your bots did, and the way back. Files can be put back for 30 days.</p>
          </div>
        </div>
      </header>
      <div className="tm-page-scroll">
        <div className="tm-page-column">
          <div className="tm-ed-filter" role="group" aria-label="Show">
            <button type="button" aria-pressed={filter === "all"} onClick={() => setFilter("all")}>Everything</button>
            <button type="button" aria-pressed={filter === "files"} onClick={() => setFilter("files")}>Changed files</button>
          </div>
          {error && <p className="tm-problem" role="alert">{error} <button type="button" className="tm-btn-text" onClick={() => void load()}>Try again</button></p>}
          {jobs && !days.length && !error && <div className="tm-page-empty"><p>{filter === "files" ? "No files were changed yet." : "Nothing yet."}</p><p className="tm-page-empty-sub">What a bot does appears here, with an Undo beside every file.</p></div>}
          {days.map((d) => <Day key={d.day} day={d.day} jobs={d.jobs} onFiles={onFiles} />)}
          {more && jobs && <button type="button" className="tm-btn-subtle" onClick={() => void load(jobs.at(-1)!.at)}>Show earlier</button>}
        </div>
      </div>
    </section>
  );
}
