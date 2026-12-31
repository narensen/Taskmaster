import { memo, useEffect, useState } from "react";
import { ChevronRight, FileText, Globe, PencilLine, Search, SquareTerminal, Wrench } from "lucide-react";
import { providerName } from "../src/providers/logos";
import type { CodeThread, Entry, Touched } from "../src/next/code/codeApi";
import { LIMITS, resetWords } from "../src/next/code/limits";
import { byBot, parts, step, type StepKind, type Turn } from "../src/next/code/threadLog";
import { formatElapsed, formatPosted } from "../src/next/store/humanize";
import { NextMarkdown } from "../src/next/ui/NextMarkdown";
import type { CodeCalls } from "./code";
import { Patch } from "./CodeChanges";

const ICONS: Record<StepKind, typeof FileText> = { run: SquareTerminal, edit: PencilLine, read: FileText, find: Search, web: Globe, other: Wrench };
/** While it works, only the newest steps stand there. */
const LIVE = 4;
const fileName = (path: string) => path.split("/").pop() || path;

export function Count({ added, removed }: { added: number; removed: number }) {
  if (!added && !removed) return null;
  return <span className="pc-count">{added > 0 && <b>+{added}</b>}{removed > 0 && <i>−{removed}</i>}</span>;
}

const Step = memo(function Step({ thread, entry, calls, live }: { thread: Pick<CodeThread, "id" | "cwd">; entry: Entry; calls: CodeCalls; live: boolean }) {
  const [open, setOpen] = useState(false);
  const [whole, setWhole] = useState<Entry>();
  // The end of a long output is asked for only when somebody opens it.
  useEffect(() => {
    if (!open || !entry.more) return;
    let on = true;
    calls.entry(thread.id, entry.n).then((e) => on && setWhole(e), () => undefined);
    return () => { on = false; };
  }, [open, entry, calls, thread.id]);
  if (entry.kind === "text") return <div className="pc-between"><NextMarkdown text={entry.text ?? ""} /></div>;
  if (entry.kind === "person") return <p className="cloud-msg-user is-small">{entry.text}</p>;
  if (entry.kind === "thought") return <p className="pc-thought">{(entry.text ?? "").trim().split("\n").at(-1)?.replace(/[*_#`]/g, "")}</p>;
  if (entry.kind === "asked") return <p className="pc-thought">{entry.questions?.some((q) => q.said.length) ? `You answered: ${entry.questions.map((q) => q.said.join(", ")).filter(Boolean).join(" · ")}` : "You skipped a question."}</p>;
  if (entry.kind !== "tool") return null;
  const { kind, verb, what } = step(entry, thread.cwd);
  const Icon = ICONS[kind];
  const shown = whole ?? entry;
  const holds = Boolean(shown.diff || shown.out);
  return (
    <div className="pc-step" data-running={(live && entry.ok === undefined) || undefined} data-failed={entry.ok === false || undefined}>
      <button type="button" disabled={!holds} aria-expanded={holds ? open : undefined} onClick={() => setOpen(!open)}>
        <Icon size={15} aria-hidden /><span>{verb} <b>{kind === "edit" || kind === "read" ? fileName(what) : what.split("\n")[0]}</b></span>
        {entry.ok === false && <em>{entry.refused ? "Not allowed" : "Failed"}</em>}
      </button>
      {open && (shown.diff ? <Patch patch={shown.diff} /> : <pre>{shown.out}</pre>)}
    </div>
  );
});

export const CodeTurn = memo(function CodeTurn({ thread, turn, last, calls, open, show, again, pick }: {
  thread: CodeThread; turn: Turn; last: boolean; calls: CodeCalls;
  open: (id: string) => void;
  /** The changes of this message, at one file when one was pressed. */
  show: (turn: number, path?: string) => void;
  again: (words: string, files: string[]) => void;
  pick: () => void;
}) {
  const { person, told, helpers, plan, steps, answer, end, back, notes } = parts(turn);
  const live = last && !end && (thread.state === "working" || thread.state === "asking");
  const [all, setAll] = useState(false);
  const files = ((end?.files as Touched[] | undefined) ?? []).filter((f) => !f.theirs);
  const todo = (plan?.steps ?? []) as { text: string; state: string }[];
  const now = todo.find((s) => s.state === "doing") ?? todo.find((s) => s.state === "waiting");
  const tools = steps.filter((e) => e.kind === "tool").length;
  const folded = !live && !all && steps.length > 0;
  const seen = live && !all ? steps.slice(-LIVE) : steps;
  return (
    <article className="cloud-turn pc-turn" data-live={live || undefined}>
      {told.filter((e) => e.by && e.by !== thread.parent && !byBot(e.by)).map((e) => <button type="button" key={e.n} className="ph-quiet pc-report" disabled={e.by === "taskmaster"} onClick={() => open(e.by!)}>{e.by === "taskmaster" ? "Taskmaster came back" : `${e.from ?? "A helper"} reported`}</button>)}
      {person && byBot(person.by) && <small className="pc-from">From {person.from ?? "a bot"}</small>}
      {person && (!person.by || person.by === thread.parent || byBot(person.by)) && <p className="cloud-msg-user">{person.text}{Array.isArray(person.files) && person.files.length > 0 && <small>{(person.files as string[]).map(fileName).join(", ")}</small>}</p>}
      <div className="cloud-msg-bot">
        {steps.length > 0 && !live && <button type="button" className="pc-worked" aria-expanded={!folded} onClick={() => setAll(!all)}><ChevronRight size={15} aria-hidden />{tools ? `${tools} ${tools === 1 ? "step" : "steps"}` : "What it thought"}{end?.secs ? ` in ${formatElapsed(end.secs)}` : ""}</button>}
        {live && !all && steps.length > LIVE && <button type="button" className="pc-worked" onClick={() => setAll(true)}><ChevronRight size={15} aria-hidden />{steps.length - LIVE} earlier</button>}
        {!folded && seen.length > 0 && <div className="pc-steps">{seen.map((e) => <Step key={e.n} thread={thread} entry={e} calls={calls} live={live} />)}</div>}
        {live && now && <p className="pc-now">{now.text}<small>{todo.filter((s) => s.state === "done").length} of {todo.length}</small></p>}
        {helpers.map((e) => <button type="button" key={e.n} className="cloud-ghost pc-helper" onClick={() => open(e.id!)}>{e.title}<small>{providerName(e.engine ?? "")}</small></button>)}
        {answer.map((e) => <div key={e.n} className="cloud-reply" aria-busy={live && thread.state === "working"}><NextMarkdown text={e.text ?? ""} /></div>)}
        {live && !answer.length && thread.state === "working" && <p className="ph-aside ph-dots" aria-label="Working"><i /><i /><i /></p>}
        {files.length > 0 && (
          <div className="pc-files">
            {files.slice(0, 4).map((f) => <button type="button" key={f.path} onClick={() => show(turn.turn, f.path)}><span>{fileName(f.path)}</span><Count added={f.added} removed={f.removed} /></button>)}
            {files.length > 4 && <button type="button" onClick={() => show(turn.turn)}>{files.length - 4} more</button>}
          </div>
        )}
        {end?.limit && (
          <div className="cloud-handoff" role="status">
            <strong>{LIMITS[end.limit.kind](providerName(end.limit.engine))}</strong><p>{resetWords(end.limit, end.at)}</p>
            {last && <div className="cloud-actions"><button type="button" className="cloud-chip" onClick={() => again(person?.text ?? "Go on.", (person?.files as string[] | undefined) ?? [])}>Retry</button><button type="button" className="cloud-chip" onClick={pick}>Switch</button></div>}
          </div>
        )}
        {end?.text && !end.limit && <p className="pc-stopped" data-bad={end.state === "failed" || undefined}>{end.text}{last && person && <button type="button" className="ph-quiet" onClick={() => again(person.by ? "Go on." : person.text ?? "Go on.", person.by ? [] : (person.files as string[] | undefined) ?? [])}>Try again</button>}</p>}
        {back.length > 0 && <p className="pc-note cloud-muted">{back.at(-1)!.undo ? "The changes are there again." : `The files are as they were before message ${back.at(-1)!.to}.`}</p>}
        {notes.filter((e) => e.kind === "shipped").map((e) => <p key={e.n} className="pc-note cloud-muted">{e.url ? "Sent to GitHub." : e.commit ? "Committed." : "Pushed."}</p>)}
        {end && <time className="pc-when">{formatPosted(Date.parse(end.at))}</time>}
      </div>
    </article>
  );
}, (a, b) => a.turn === b.turn && a.last === b.last && a.calls === b.calls && a.thread.id === b.thread.id && (!a.last || a.thread.state === b.thread.state));
