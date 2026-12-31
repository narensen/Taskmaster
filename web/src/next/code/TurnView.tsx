import { memo, useEffect, useMemo, useState } from "react";
import { Brain, ChevronRight, CircleSlash, FileText, Globe, PencilLine, RotateCcw, Search, Sparkle, SquareTerminal, Target, Wrench, X } from "lucide-react";
import { providerName } from "../../providers/logos";
import { formatElapsed, formatPosted } from "../store/humanize";
import { go } from "../store/router";
import { NextMarkdown } from "../ui/NextMarkdown";
import { code, type CodeThread, type Entry, type Touched } from "./codeApi";
import { complain } from "./codeStore";
import { Copy } from "./Copy";
import { DiffLines } from "./DiffLines";
import { HelperCard, Report, threadPath } from "./Helpers";
import { isPicture, Pictures } from "./pictures";
import { parts, shortCount, step, type StepKind, type Turn } from "./threadLog";

const ICONS: Record<StepKind, typeof FileText> = { run: SquareTerminal, edit: PencilLine, read: FileText, find: Search, web: Globe, other: Wrench };
/** While it works, only this many of the newest steps stand there. A long turn may have hundreds. */
const LIVE_STEPS = 14;

export const fileName = (path: string) => path.split("/").pop() || path;

export function Count({ added, removed }: { added: number; removed: number }) {
  if (!added && !removed) return null;
  return <span className="tm-code-count tm-tabular">{added > 0 && <b>+{added}</b>}{removed > 0 && <i>−{removed}</i>}</span>;
}

const ToolRow = memo(function ToolRow({ threadId, cwd, entry, live }: { threadId: string; cwd: string; entry: Entry; live: boolean }) {
  const [open, setOpen] = useState(false);
  const [whole, setWhole] = useState<Entry | null>(null);
  const { kind, verb, what } = step(entry, cwd);
  const Icon = entry.refused ? CircleSlash : ICONS[kind];
  const shown = whole ?? entry;
  const running = entry.ok === undefined && live;
  const failed = entry.ok === false;
  const holds = Boolean(entry.out || entry.diff || kind === "run");
  const stats = entry.diff ? count(entry.diff) : null;
  const toggle = () => {
    setOpen(!open);
    if (!open && entry.more && !whole) code.entry(threadId, entry.n).then(setWhole, (e) => complain(e, "The rest could not be read."));
  };
  return (
    <div className="tm-code-step" data-kind={kind} data-running={running || undefined} data-failed={failed || undefined}>
      <button type="button" className="tm-code-step-head" onClick={toggle} disabled={!holds} aria-expanded={holds ? open : undefined}>
        <Icon size={14} strokeWidth={1.8} aria-hidden />
        <span className="tm-code-step-verb">{entry.refused ? "Not allowed" : running && kind === "run" ? "Running" : verb}</span>
        <span className="tm-code-step-what tm-mono">{what.split("\n")[0]}</span>
        {stats && <Count {...stats} />}
        {failed && !entry.refused && <span className="tm-code-step-bad">Did not work</span>}
        {holds && <ChevronRight size={13} className="tm-code-turnable" aria-hidden />}
      </button>
      {open && (
        <div className="tm-code-step-body">
          <Copy text={() => (kind === "run" ? `$ ${what}\n${shown.out ?? ""}` : shown.diff ?? shown.out ?? "")} what={kind === "run" ? "the command and what it printed" : "this"} />
          {kind === "run" && what.includes("\n") && <pre className="tm-mono">{what}</pre>}
          {shown.diff ? <DiffLines path={what || "file"} patch={shown.diff} /> : shown.out ? <pre className="tm-mono">{shown.out}</pre> : <p>{running ? "Nothing printed yet." : "It printed nothing."}</p>}
        </div>
      )}
    </div>
  );
});

function count(diff: string): { added: number; removed: number } {
  let added = 0;
  let removed = 0;
  for (const line of diff.split("\n")) {
    if (line.startsWith("+") && !line.startsWith("+++")) added++;
    else if (line.startsWith("-") && !line.startsWith("---")) removed++;
  }
  return { added, removed };
}

const Thought = memo(function Thought({ entry, live }: { entry: Entry; live: boolean }) {
  const [open, setOpen] = useState(false);
  const text = entry.text ?? "";
  // The newest line of a thought while it is thought, the first one afterwards.
  const line = (live ? text.trimEnd().split("\n").at(-1) : text.trim().split("\n")[0])?.replace(/[*_#`]/g, "") ?? "";
  return (
    <div className="tm-code-step" data-kind="thought">
      <button type="button" className="tm-code-step-head" onClick={() => setOpen(!open)} aria-expanded={open}>
        <Brain size={14} strokeWidth={1.8} aria-hidden />
        <span className="tm-code-step-what is-thought">{line}</span>
        <ChevronRight size={13} className="tm-code-turnable" aria-hidden />
      </button>
      {open && <div className="tm-code-thought"><NextMarkdown text={text} /></div>}
    </div>
  );
});

function Steps({ thread, entries, live }: { thread: CodeThread; entries: Entry[]; live: boolean }) {
  const [all, setAll] = useState(false);
  const cut = live && !all ? Math.max(0, entries.length - LIVE_STEPS) : 0;
  return (
    <div className="tm-code-steps">
      {cut > 0 && <button type="button" className="tm-btn-text" onClick={() => setAll(true)}>{cut} earlier {cut === 1 ? "step" : "steps"}</button>}
      {entries.slice(cut).map((e, i, shown) =>
        e.kind === "tool" ? <ToolRow key={e.n} threadId={thread.id} cwd={thread.cwd} entry={e} live={live} />
        : e.kind === "thought" ? <Thought key={e.n} entry={e} live={live && i === shown.length - 1} />
        : <NextMarkdown key={e.n} text={e.text ?? ""} />)}
    </div>
  );
}

/** All of them, and how many cost next to nothing because the provider had read them before. */
function tokenWords(t: Entry["tokens"]): string | null {
  const all = t ? t.input + t.output + t.cached : 0;
  if (!t || !all) return null;
  const known = Math.round((t.cached / all) * 100);
  return `${shortCount(all)} tokens${known >= 10 ? `, ${known}% from cache` : ""}`;
}

/** One clock, only while this thread works. */
function LiveFoot({ since }: { since: string }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = window.setInterval(() => !document.hidden && setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);
  return <footer className="tm-code-foot tm-tabular">Working for {formatElapsed((now - Date.parse(since)) / 1000)}</footer>;
}

const LIMITS = {
  quota: (who: string) => `${who} has used up what your plan allows for now.`,
  rate_limit: (who: string) => `${who} asked to slow down.`,
  auth: (who: string) => `${who} needs you to sign in again.`,
  balance: (who: string) => `${who} has no balance left.`,
};

function resetWords(limit: NonNullable<Entry["limit"]>, at: string): string {
  if (limit.reset) return `It is back ${/^\d/.test(limit.reset) ? "at " : ""}${limit.reset}.`;
  if (!limit.after) return "";
  const when = new Date(new Date(at).getTime() + limit.after * 1000);
  return `It is back at ${when.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}.`;
}

const Files = memo(function Files({ files, onOpen }: { files: Touched[]; onOpen: (path?: string) => void }) {
  const added = files.reduce((n, f) => n + f.added, 0);
  const removed = files.reduce((n, f) => n + f.removed, 0);
  return (
    <div className="tm-code-files">
      <button type="button" className="tm-code-files-all" onClick={() => onOpen()}>
        {files.length} {files.length === 1 ? "file" : "files"} changed <Count added={added} removed={removed} />
      </button>
      {files.slice(0, 5).map((f) => (
        <button key={f.path} type="button" className="tm-code-file" title={f.path} onClick={() => onOpen(f.path)}>
          <span className="tm-mono">{fileName(f.path)}</span><Count added={f.added} removed={f.removed} />
        </button>
      ))}
      {files.length > 5 && <button type="button" className="tm-code-file" onClick={() => onOpen()}>{files.length - 5} more</button>}
    </div>
  );
});

const listed = (names: string[]) => (names.length > 3 ? `${names.slice(0, 2).join(", ")} and ${names.length - 2} more` : names.join(", ").replace(/, ([^,]*)$/, " and $1"));

export interface TurnDoes {
  changes: (turn: number, path?: string) => void;
  back: (turn: number, undo: boolean) => void;
  again: (turn: Turn) => void;
  switchEngine: () => void;
  build: () => void;
}

export const TurnView = memo(function TurnView({ thread, turn, last, does }: { thread: CodeThread; turn: Turn; last: boolean; does: TurnDoes }) {
  const { person, told, helpers, places, steps, answer, end, back } = parts(turn);
  const live = last && !end && (thread.state === "working" || thread.state === "asking");
  // With one or two steps there is nothing to put away.
  const [open, setOpen] = useState(false);
  const fold = !live && steps.length > 2;
  const touched = (end?.files as Touched[] | undefined) ?? [];
  const files = touched.filter((f) => !f.theirs);
  const theirs = touched.filter((f) => f.theirs).map((f) => fileName(f.path));
  const used = person?.used && person.used !== person.model ? person.used : null;
  const secs = end?.secs ?? 0;
  const sent = (person?.files as string[] | undefined) ?? [];
  const shots = useMemo(() => sent.filter(isPicture).map((path) => ({ name: fileName(path), path })), [person]); // eslint-disable-line react-hooks/exhaustive-deps
  const others = sent.filter((f) => !isPicture(f));
  const went = end && (end.state === "failed" || end.state === "stopped");
  return (
    <article className="tm-code-turn" data-live={live || undefined} data-went={went ? end.state : undefined} data-turn={turn.turn} data-testid="code-turn">
      <i className="tm-code-knot" aria-hidden />
      {told.filter((e) => e.by && e.by !== thread.parent).map((e) => <Report key={e.n} entry={e} />)}
      {person && (!person.by || person.by === thread.parent) && (
        <div className="tm-code-said" data-by={person.by ? "" : undefined}>
          {person.by && <button type="button" className="tm-btn-text" onClick={() => go(threadPath(person.by!))}>From “{person.from ?? "another thread"}”</button>}
          {person.text && <p>{person.text}</p>}
          {shots.length > 0 && <div className="tm-code-said-files"><Pictures shots={shots} /></div>}
          {others.length > 0 && <div className="tm-code-said-files">{others.map((f) => <span key={f} title={f}>{fileName(f)}</span>)}</div>}
          {person.text && <Copy text={person.text} what="this message" />}
        </div>
      )}
      {places?.places && (
        <p className="tm-code-places" title="Found with .flow, Taskmaster’s own code search, before the agent began">
          <Target size={13} strokeWidth={1.9} aria-hidden /> Pointed at {places.places.slice(0, 3).map((p, i) => <span key={p.path}><code className="tm-mono" title={p.path}>{fileName(p.path)}</code>{i < Math.min(places.places!.length, 3) - 1 && ","}</span>)}{places.places.length > 3 && ` and ${places.places.length - 3} more`}
        </p>
      )}
      {fold ? (
        <div className="tm-code-worked">
          <button type="button" className="tm-code-worked-head" onClick={() => setOpen(!open)} aria-expanded={open}>
            <ChevronRight size={13} className="tm-code-turnable" aria-hidden />
            {steps.length} steps in {formatElapsed(secs)}
          </button>
          {open && <Steps thread={thread} entries={steps} live={false} />}
        </div>
      ) : steps.length > 0 && <Steps thread={thread} entries={steps} live={live} />}
      {helpers.length > 0 && <div className="tm-code-helpers">{helpers.map((e) => <HelperCard key={e.n} entry={e} />)}</div>}
      {answer.map((e) => <NextMarkdown key={e.n} text={e.text ?? ""} />)}
      {live && !answer.length && thread.state === "working" && !steps.some((e) => e.kind === "tool" && e.ok === undefined) && <p className="tm-code-wait"><i /><i /><i /><span className="sr-only">Working</span></p>}
      {live && person && thread.state === "working" && <LiveFoot since={person.at} />}
      {files.length > 0 && <Files files={files} onOpen={(path) => does.changes(turn.turn, path)} />}
      {theirs.length > 0 && <p className="tm-code-theirs">{listed(theirs)} changed too, but not by the agent. {theirs.length === 1 ? "It is" : "They are"} left alone when you go back or commit.</p>}
      {end?.limit && (
        <div className="tm-code-limit" role="status">
          <p><strong>{LIMITS[end.limit.kind](providerName(end.limit.engine))}</strong> {resetWords(end.limit, end.at)}</p>
          {last && <div><button type="button" className="tm-btn-subtle" onClick={does.switchEngine}>Switch</button><button type="button" className="tm-btn-accent" onClick={() => does.again(turn)}>Retry</button></div>}
        </div>
      )}
      {end?.text && !end.limit && (
        <p className="tm-code-stopped" data-bad={end.state === "failed" || undefined}>
          {/closed its output/.test(end.text) ? `${providerName(person?.engine ?? thread.engine)} stopped before it could answer. Start it once in a terminal to see why.` : end.text} {last && person && <button type="button" className="tm-btn-text" onClick={() => does.again(turn)}><RotateCcw size={12} aria-hidden /> Try again</button>}
        </p>
      )}
      {end && (
        <footer className="tm-code-foot tm-tabular">
          {answer.length > 0 && <Copy text={() => answer.map((e) => e.text ?? "").join("\n\n")} what="the answer" />}
          <span title={new Date(end.at).toLocaleString()}>{[formatPosted(Date.parse(end.at)), formatElapsed(secs), tokenWords(end.tokens), used ?? (person?.engine && person.engine !== thread.engine ? providerName(person.engine) : null)].filter(Boolean).join(" · ")}</span>
          {last && person?.mode === "plan" && !went && answer.length > 0 && <button type="button" className="tm-btn-accent" onClick={does.build} data-testid="code-build"><Sparkle size={13} aria-hidden /> Build it</button>}
          {files.length > 0 && <button type="button" className="tm-btn-text tm-code-back" onClick={() => does.back(turn.turn, false)}><RotateCcw size={12} aria-hidden /> Go back to before this</button>}
        </footer>
      )}
      {back.map((e, i) => (
        <p key={e.n} className="tm-code-restored">
          {e.undo ? "The changes are there again." : `The files are as they were before message ${e.to}.`}
          {e.kept && e.kept.length > 0 && ` Left alone, because you changed ${e.kept.length === 1 ? "it" : "them"} since: ${e.kept.map(fileName).join(", ")}.`}
          {last && i === back.length - 1 && !e.undo && <button type="button" className="tm-btn-text" onClick={() => does.back(e.to ?? 0, true)}><X size={12} aria-hidden /> Undo that</button>}
        </p>
      ))}
    </article>
  );
}, (a, b) => a.turn === b.turn && a.last === b.last && a.does === b.does && a.thread.engine === b.thread.engine && a.thread.id === b.thread.id && (!a.last || a.thread.state === b.thread.state));
