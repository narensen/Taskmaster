import { Fragment, memo, useEffect, useMemo, useState, type ReactNode } from "react";
import { Bot, Brain, ChevronRight, CircleSlash, FileText, GitBranch, GitCommitHorizontal, GitPullRequestArrow, Globe, MessageCircleQuestion, PencilLine, RotateCcw, Search, Sparkle, Split, SquareTerminal, Target, Undo2, Wrench, X } from "lucide-react";
import { providerName } from "../../providers/logos";
import { formatElapsed, formatPosted } from "../store/humanize";
import { go } from "../store/router";
import { NextMarkdown } from "../ui/NextMarkdown";
import { code, type CodeThread, type Entry, type Touched } from "./codeApi";
import { complain } from "./codeStore";
import { Copy } from "./Copy";
import { DiffLines } from "./DiffLines";
import { HelperCard, Report, threadPath } from "./Helpers";
import { Later, Plan, clockOf } from "./Live";
import { isPicture, Pictures } from "./pictures";
import { parts, shortCount, step, stretches, type StepKind, type Turn } from "./threadLog";

const ICONS: Record<StepKind, typeof FileText> = { run: SquareTerminal, edit: PencilLine, read: FileText, find: Search, web: Globe, other: Wrench };
/** While it works, only this many of the newest steps stand there. A long turn may have hundreds. */
const LIVE_STEPS = 14;

export const fileName = (path: string) => path.split("/").pop() || path;

export function Count({ added, removed }: { added: number; removed: number }) {
  if (!added && !removed) return null;
  return <span className="tm-code-count tm-tabular">{added > 0 && <b>+{added}</b>}{removed > 0 && <i>−{removed}</i>}</span>;
}

/** What went out of the thread: a commit, a push, a pull request. */
function Shipped({ entry }: { entry: Entry }) {
  const steps = (entry.steps ?? []) as unknown as string[];
  const did = [entry.commit && "Committed", steps.includes("push") && (entry.commit ? "pushed" : "Pushed")].filter(Boolean).join(" and ") || "Sent";
  return (
    <p className="tm-code-mark" data-testid="code-shipped">
      {entry.url ? <GitPullRequestArrow size={13} aria-hidden /> : <GitCommitHorizontal size={13} aria-hidden />} {did}{entry.commit && <> <code className="tm-mono">{entry.commit.slice(0, 7)}</code></>}{entry.branch && <> on <code className="tm-mono">{entry.branch}</code></>}{entry.url && <> · <a href={entry.url} target="_blank" rel="noreferrer">Pull request {/\/(\d+)$/.exec(entry.url)?.[1] ?? ""}</a></>}
    </p>
  );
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
        <span className="tm-code-step-verb">{entry.refused ? "Not allowed" : running && kind === "run" ? "Running" : running ? verb.replace(/^Used /, "Using ") : verb}</span>
        <span className="tm-code-step-what tm-mono" data-file={(kind === "edit" || kind === "read") && what ? what : undefined}>{what.split("\n")[0]}</span>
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

type Under = Map<string, Entry[]>;

/** Work the engine gave to an agent of its own. Closed, it says what that one does now. */
function Sub({ thread, entry, inner, under, live }: { thread: CodeThread; entry: Entry; inner: Entry[]; under: Under; live: boolean }) {
  const [open, setOpen] = useState(false);
  const { what } = step(entry, thread.cwd);
  const running = entry.ok === undefined && live;
  const last = inner.findLast((e) => e.kind === "tool");
  const doing = running && last ? step(last, thread.cwd) : null;
  const tools = inner.filter((e) => e.kind === "tool").length;
  return (
    <div className="tm-code-sub" data-open={open || undefined} data-testid="code-sub">
      <div className="tm-code-step" data-kind="sub" data-running={running || undefined} data-failed={entry.ok === false || undefined}>
        <button type="button" className="tm-code-step-head" onClick={() => setOpen(!open)} aria-expanded={open}>
          <Bot size={14} strokeWidth={1.8} aria-hidden />
          <span className="tm-code-step-verb">Subagent</span>
          <span className="tm-code-step-what">{what.split("\n")[0]}</span>
          <small className="tm-tabular">{doing ? `${doing.verb} ${doing.what.split("\n")[0]!.split("/").pop()}` : `${tools} ${tools === 1 ? "step" : "steps"}`}</small>
          <ChevronRight size={13} className="tm-code-turnable" aria-hidden />
        </button>
      </div>
      {open && <div className="tm-code-sub-in"><Steps thread={thread} entries={inner} under={under} live={running} />{entry.out && <NextMarkdown text={entry.out} />}</div>}
    </div>
  );
}

/** What was asked, and what the person said to it. */
function Asked({ entry }: { entry: Entry }) {
  const [open, setOpen] = useState(false);
  const all = entry.questions ?? [];
  const said = all.map((q) => q.said.join(", ")).filter(Boolean).join(" · ");
  return (
    <div className="tm-code-step" data-kind="asked">
      <button type="button" className="tm-code-step-head" onClick={() => setOpen(!open)} aria-expanded={open}>
        <MessageCircleQuestion size={14} strokeWidth={1.8} aria-hidden />
        <span className="tm-code-step-verb">{said ? "You answered" : "You skipped"}</span>
        <span className="tm-code-step-what">{said || all[0]?.text}</span>
        <ChevronRight size={13} className="tm-code-turnable" aria-hidden />
      </button>
      {open && <dl className="tm-code-asked">{all.map((q, i) => <div key={i}><dt>{q.text}</dt><dd>{q.said.join(", ") || "No answer"}</dd></div>)}</dl>}
    </div>
  );
}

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

function Steps({ thread, entries, under, live }: { thread: CodeThread; entries: Entry[]; under: Under; live: boolean }) {
  const [all, setAll] = useState(false);
  const cut = live && !all ? Math.max(0, entries.length - LIVE_STEPS) : 0;
  return (
    <div className="tm-code-steps">
      {cut > 0 && <button type="button" className="tm-btn-text" onClick={() => setAll(true)}>{cut} earlier {cut === 1 ? "step" : "steps"}</button>}
      {entries.slice(cut).map((e, i, shown) =>
        e.kind === "tool" && under.has(e.id ?? "") ? <Sub key={e.n} thread={thread} entry={e} inner={under.get(e.id!)!} under={under} live={live} />
        : e.kind === "asked" ? <Asked key={e.n} entry={e} />
        : e.kind === "compacted" ? <p key={e.n} className="tm-code-mark">Its memory was full, so the conversation was made shorter for it.</p>
        : e.kind === "tool" ? <ToolRow key={e.n} threadId={thread.id} cwd={thread.cwd} entry={e} live={live} />
        : e.kind === "thought" ? <Thought key={e.n} entry={e} live={live && i === shown.length - 1} />
        : <NextMarkdown key={e.n} text={e.text ?? ""} />)}
    </div>
  );
}

/** All of them, and how many cost next to nothing because the provider had read them before. */
function tokenWords(t: Entry["tokens"]): ReactNode {
  const all = t ? t.input + t.output + t.cached : 0;
  if (!t || !all) return null;
  const known = Math.round((t.cached / all) * 100);
  return <>{shortCount(all)} tokens{known >= 10 && <span className="tm-code-less">, {known}% from cache</span>}</>;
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

/** Steps, folded when they are over. With one or two there is nothing to put away. */
function Stretch({ thread, entries, under, live, secs }: { thread: CodeThread; entries: Entry[]; under: Under; live: boolean; secs: number | null }) {
  const [open, setOpen] = useState(false);
  if (live || entries.length <= 2) return <Steps thread={thread} entries={entries} under={under} live={live} />;
  return (
    <div className="tm-code-worked">
      <button type="button" className="tm-code-worked-head" onClick={() => setOpen(!open)} aria-expanded={open}>
        <ChevronRight size={13} className="tm-code-turnable" aria-hidden />
        {entries.length} steps{secs !== null && ` in ${formatElapsed(secs)}`}
      </button>
      {open && <Steps thread={thread} entries={entries} under={under} live={false} />}
    </div>
  );
}

/** What the person said while it worked, where the agent heard it. */
function Between({ entry }: { entry: Entry }) {
  const files = (entry.files as string[] | undefined) ?? [];
  return (
    <div className="tm-code-said is-mid" data-sending={entry.sent === false || undefined} data-testid="code-mid">
      {entry.text && <p>{entry.text}</p>}
      {files.length > 0 && <div className="tm-code-said-files">{files.map((f) => <span key={f} title={f}>{fileName(f)}</span>)}</div>}
    </div>
  );
}

const LIMITS = {
  quota: (who: string) => `${who} has used up what your plan allows for now.`,
  rate_limit: (who: string) => `${who} asked to slow down.`,
  auth: (who: string) => `${who} needs you to sign in again.`,
  balance: (who: string) => `${who} has no balance left.`,
};

function resetWords(limit: NonNullable<Entry["limit"]>, at: string): string {
  if (limit.when) return `It is back ${clockOf(limit.when)}.`;
  if (limit.reset) return `It is back ${/^\d/.test(limit.reset) ? "at " : ""}${limit.reset}.`;
  if (!limit.after) return "";
  const when = new Date(new Date(at).getTime() + limit.after * 1000);
  return `It is back at ${when.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}.`;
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
        <button key={f.path} type="button" className="tm-code-file" title={f.path} data-file={f.path} onClick={() => onOpen(f.path)}>
          <span className="tm-mono">{fileName(f.path)}</span><Count added={f.added} removed={f.removed} />
        </button>
      ))}
      {files.length > 5 && <button type="button" className="tm-code-file" onClick={() => onOpen()}>{files.length - 5} more</button>}
    </div>
  );
});

const listed = (names: string[]) => (names.length > 3 ? `${names.slice(0, 2).join(", ")} and ${names.length - 2} more` : names.join(", ").replace(/, ([^,]*)$/, " and $1"));

const SplitFrom = ({ entry }: { entry: Entry }) => <p className="tm-code-mark"><Split size={12} aria-hidden /> Split off from <button type="button" className="tm-btn-text" onClick={() => go(threadPath(entry.id!))}>{entry.title}</button> here</p>;

/** Messages the person took back. The agent does not know of them, and they can be read. */
export function Cut({ turns, thread, does, last }: { turns: Turn[]; thread: CodeThread; does: TurnDoes; last: boolean }) {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const n = turns.length;
  const note = turns.at(-1)!.entries.findLast((e) => e.kind === "rewound" && !e.undo);
  return (
    <section className="tm-code-cut" aria-label="Taken back" data-testid="code-cut">
      <p>
        <button type="button" className="tm-code-worked-head" aria-expanded={open} onClick={() => setOpen(!open)}><ChevronRight size={13} className="tm-code-turnable" aria-hidden />{n === 1 ? "A message was" : `${n} messages were`} taken back{note?.files ? ", and the files with it" : ""}</button>
        {last && <button type="button" className="tm-btn-text" disabled={busy} onClick={() => { setBusy(true); code.unwind(thread.id).catch((e) => complain(e, "That could not be undone.")).finally(() => setBusy(false)); }}><Undo2 size={12} aria-hidden /> Undo</button>}
      </p>
      {note?.kept && note.kept.length > 0 && <p className="tm-code-theirs">Left alone, because you changed {note.kept.length === 1 ? "it" : "them"} since: {note.kept.map(fileName).join(", ")}.</p>}
      {open && turns.map((t) => <TurnView key={t.turn} thread={thread} turn={t} last={false} does={does} />)}
    </section>
  );
}

export interface TurnDoes {
  changes: (turn: number, path?: string) => void;
  /** Undo of files that were put back. */
  undo: (turn: number) => void;
  /** Ask how far to go back, beside the button that was pressed. */
  back: (turn: number, by: HTMLElement) => void;
  split: (turn: number) => void;
  again: (turn: Turn) => void;
  switchEngine: () => void;
  build: () => void;
}

export const TurnView = memo(function TurnView({ thread, turn, last, does, fresh }: { thread: CodeThread; turn: Turn; last: boolean; does: TurnDoes; /** The first entry that came while the person was away. */ fresh?: number }) {
  const { person, told, helpers, places, plan, steps, under, answer, end, back, notes } = parts(turn);
  const live = last && !end && (thread.state === "working" || thread.state === "asking");
  const pieces = stretches(steps);
  const touched = (end?.files as Touched[] | undefined) ?? [];
  const files = touched.filter((f) => !f.theirs);
  const theirs = touched.filter((f) => f.theirs).map((f) => fileName(f.path));
  const used = person?.used && person.used !== person.model ? person.used : null;
  const secs = end?.secs ?? 0;
  const sent = (person?.files as string[] | undefined) ?? [];
  const shots = useMemo(() => sent.filter(isPicture).map((path) => ({ name: fileName(path), path })), [person]); // eslint-disable-line react-hooks/exhaustive-deps
  const others = sent.filter((f) => !isPicture(f));
  // Above their own message when that is new as well, as from another window. Else above the first thing that is new.
  const line = fresh === undefined ? null : <p className="tm-code-fresh" data-fresh data-testid="code-fresh"><span>New since you left</span></p>;
  const freshAt = fresh === undefined ? null : turn.entries[0]!.n >= fresh ? "top" : answer.length && !steps.some((e) => e.n >= fresh) && !helpers.some((e) => e.n >= fresh) ? "answer" : "steps";
  const went = end && (end.state === "failed" || end.state === "stopped");
  return (
    <article className="tm-code-turn" data-live={live || undefined} data-went={went ? end.state : undefined} data-turn={turn.turn} data-testid="code-turn">
      {freshAt === "top" && line}
      <i className="tm-code-knot" aria-hidden />
      {told.filter((e) => e.by && e.by !== thread.parent).map((e) => <Report key={e.n} entry={e} />)}
      {person && (!person.by || person.by === thread.parent) && (
        <div className="tm-code-said" data-by={person.by ? "" : undefined}>
          {person.by && <button type="button" className="tm-btn-text" onClick={() => go(threadPath(person.by!))}>From “{person.from ?? "another thread"}”</button>}
          {person.text && <p>{person.text}</p>}
          {shots.length > 0 && <div className="tm-code-said-files"><Pictures shots={shots} /></div>}
          {others.length > 0 && <div className="tm-code-said-files">{others.map((f) => <span key={f} title={f}>{fileName(f)}</span>)}</div>}
          <span className="tm-code-said-do">
            {person.text && <Copy text={person.text} what="this message" />}
            {!person.by && !live && <button type="button" className="tm-icon-btn tm-code-copy" aria-label="Take this message back" data-tip="Take it back and write it anew" onClick={(e) => does.back(turn.turn, e.currentTarget)} data-testid="code-rewrite"><PencilLine size={13} aria-hidden /></button>}
          </span>
        </div>
      )}
      {places?.places && (
        <p className="tm-code-places" title="Found with .flow, Taskmaster’s own code search, before the agent began">
          <Target size={13} strokeWidth={1.9} aria-hidden /> Pointed at {places.places.slice(0, 3).map((p, i) => <span key={p.path}><code className="tm-mono" title={p.path} data-file={p.path}>{fileName(p.path)}</code>{i < Math.min(places.places!.length, 3) - 1 && ","}</span>)}{places.places.length > 3 && ` and ${places.places.length - 3} more`}
        </p>
      )}
      {freshAt === "steps" && line}
      {pieces.map((piece, i) => piece[0]!.kind === "person" ? <Between key={piece[0]!.n} entry={piece[0]!} />
        : <Stretch key={piece[0]!.n} thread={thread} entries={piece} under={under} live={live && i === pieces.length - 1} secs={pieces.length === 1 ? secs : null} />)}
      {helpers.length > 0 && <div className="tm-code-helpers">{helpers.map((e) => <HelperCard key={e.n} entry={e} />)}</div>}
      {freshAt === "answer" && line}
      {answer.map((e) => <NextMarkdown key={e.n} text={e.text ?? ""} />)}
      {live && !answer.length && thread.state === "working" && !steps.some((e) => e.kind === "tool" && e.ok === undefined) && <p className="tm-code-wait"><i /><i /><i /><span className="sr-only">Working</span></p>}
      {live && person && thread.state === "working" && <LiveFoot since={person.at} />}
      {plan && !live && <Plan entry={plan} live={false} />}
      {files.length > 0 && <Files files={files} onOpen={(path) => does.changes(turn.turn, path)} />}
      {theirs.length > 0 && <p className="tm-code-theirs">{listed(theirs)} changed too, but not by the agent. {theirs.length === 1 ? "It is" : "They are"} left alone when you go back or commit.</p>}
      {end?.limit && (
        <div className="tm-code-limit" role="status">
          <p><strong>{LIMITS[end.limit.kind](providerName(end.limit.engine))}</strong> {resetWords(end.limit, end.at)}</p>
          {last && <div><button type="button" className="tm-btn-subtle" onClick={does.switchEngine}>Switch</button><Later thread={thread} when={end.limit.when} /><button type="button" className="tm-btn-accent" onClick={() => does.again(turn)}>Retry</button></div>}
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
          <span title={new Date(end.at).toLocaleString()}>{[formatPosted(Date.parse(end.at)), formatElapsed(secs), tokenWords(end.tokens), used ?? (person?.engine && person.engine !== thread.engine ? providerName(person.engine) : null)].filter(Boolean).map((part, i) => <Fragment key={i}>{i > 0 && " · "}{part}</Fragment>)}</span>
          {last && person?.mode === "plan" && !went && answer.length > 0 && <button type="button" className="tm-btn-accent" onClick={does.build} data-testid="code-build"><Sparkle size={13} aria-hidden /> Build it</button>}
          <button type="button" className="tm-btn-text tm-code-back" onClick={(e) => does.back(turn.turn, e.currentTarget)} data-testid="code-back"><RotateCcw size={12} aria-hidden /> Go back to before this</button>
          <button type="button" className="tm-btn-text tm-code-back" data-tip="Go on from here in a second thread. This one stays as it is." onClick={() => does.split(turn.turn)} data-testid="code-split"><Split size={12} aria-hidden /> Split off</button>
        </footer>
      )}
      {back.map((e, i) => (
        <p key={e.n} className="tm-code-restored">
          {e.undo ? "The changes are there again." : `The files are as they were before message ${e.to}.`}
          {e.kept && e.kept.length > 0 && ` Left alone, because you changed ${e.kept.length === 1 ? "it" : "them"} since: ${e.kept.map(fileName).join(", ")}.`}
          {last && i === back.length - 1 && !e.undo && <button type="button" className="tm-btn-text" onClick={() => does.undo(e.to ?? 0)}><X size={12} aria-hidden /> Undo that</button>}
        </p>
      ))}
      {notes.map((e) => e.kind === "split" ? <SplitFrom key={e.n} entry={e} /> : e.kind === "shipped" ? <Shipped key={e.n} entry={e} /> : e.kind === "moved" ? <p key={e.n} className="tm-code-mark"><GitBranch size={12} aria-hidden /> From here on it works on <code className="tm-mono">{e.branch}</code>, in a folder of its own.</p> : e.kind === "nothing" ? <p key={e.n} className="tm-code-mark">{e.text}</p> : <p key={e.n} className="tm-code-mark">The conversation is shorter now. The agent keeps a summary of what was said.</p>)}
    </article>
  );
}, (a, b) => a.turn === b.turn && a.last === b.last && a.does === b.does && a.fresh === b.fresh && a.thread.engine === b.thread.engine && a.thread.id === b.thread.id && (!a.last || (a.thread.state === b.thread.state && a.thread.later === b.thread.later)));
