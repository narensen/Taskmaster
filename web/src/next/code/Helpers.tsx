import { memo, useState } from "react";
import { ChevronRight, Square } from "lucide-react";
import { ProviderLogo, providerName } from "../../providers/logos";
import { go } from "../store/router";
import { NextMarkdown } from "../ui/NextMarkdown";
import { code, type Ask, type CodeThread, type Entry } from "./codeApi";
import { complain, useCode } from "./codeStore";
import { Copy } from "./Copy";
import { Count } from "./TurnView";

export const threadPath = (id: string) => `/code/${encodeURIComponent(id)}`;

/** Whether it has something to do. One that was just made has not begun, but will. */
export const atWork = (t: CodeThread) => t.state === "working" || t.state === "asking" || (t.state === "idle" && (t.turns === 0 || t.queue.length > 0));

export function helperWords(t: CodeThread): string {
  if (t.behind) return "Begins when this message is done";
  if (t.state === "asking" || t.admin?.length) return "Waits for you";
  if (t.state === "failed") return "Did not finish";
  if (t.state === "stopped") return "Stopped";
  return atWork(t) ? "At work" : "Done";
}

/** A command an agent wants to run, and the answer to it. */
export function AskCard({ thread, ask, who }: { thread: string; ask: Ask; who: string }) {
  const answer = (yes: boolean, all: boolean) => void code.answer(thread, ask.id, yes, all).catch((e) => complain(e, "The answer did not arrive."));
  return (
    <div className="tm-code-ask" role="alertdialog" aria-label={`${who} asks`} data-testid="code-ask">
      <p>{who} wants to {ask.command ? "run" : ask.url ? "open" : `use ${ask.tool}`}</p>
      <pre className="tm-mono">{ask.command ?? ask.url ?? (ask.paths ?? []).join("\n")}</pre>
      <div>
        <button type="button" className="tm-btn-accent" onClick={() => answer(true, false)}>Yes</button>
        <button type="button" className="tm-btn-subtle" onClick={() => answer(true, true)}>Yes to all for this message</button>
        <button type="button" className="tm-btn-subtle" onClick={() => answer(false, false)}>No</button>
      </div>
    </div>
  );
}

/** A helper where the agent called it, as it is now. */
export const HelperCard = memo(function HelperCard({ entry }: { entry: Entry }) {
  const now = useCode((s) => s.threads.find((t) => t.id === entry.id));
  const engine = now?.engine ?? entry.engine ?? "";
  const work = now && atWork(now);
  return (
    <div className="tm-code-helper" data-state={now?.state} data-work={work || undefined} data-testid="code-helper">
      <button type="button" disabled={!now} onClick={() => go(threadPath(entry.id!))}>
        <span className="tm-code-helper-logo"><ProviderLogo id={engine} size={15} /></span>
        <span className="tm-code-helper-title">{now?.title ?? entry.title}</span>
        <span className="tm-code-helper-sub">{now ? helperWords(now) : "Deleted"} · {[providerName(engine), now?.model].filter(Boolean).join(", ")}{entry.mode === "plan" ? " · only reads" : entry.branch ? " · its own copy" : ""}</span>
        {now && <Count added={now.added} removed={now.removed} />}
      </button>
      {work && <button type="button" className="tm-icon-btn" aria-label={`Stop ${now.title}`} data-tip="Stop this helper" onClick={() => void code.stop(now.id).catch((e) => complain(e, "It could not be stopped."))}><Square size={11} fill="currentColor" aria-hidden /></button>}
    </div>
  );
});

/** What a helper reported to its agent. The agent has read it; the person may. */
export function Report({ entry }: { entry: Entry }) {
  const [open, setOpen] = useState(false);
  const text = entry.text ?? "";
  const line = text.split("\n").find((l) => l.trim())?.replace(/[*_#`]/g, "") ?? "";
  return (
    <div className="tm-code-report" data-testid="code-report">
      <button type="button" className="tm-code-report-head" aria-expanded={open} onClick={() => setOpen(!open)}>
        <ChevronRight size={13} className="tm-code-turnable" aria-hidden />
        <b>{entry.by === "taskmaster" ? "Taskmaster came back" : `${entry.from ?? "A helper"} reported`}</b>{!open && <span>{line}</span>}
      </button>
      {open && <div className="tm-code-report-body"><NextMarkdown text={text} /><footer><Copy text={text} what="the report" />{entry.by !== "taskmaster" && <button type="button" className="tm-btn-text" onClick={() => go(threadPath(entry.by!))}>Open the helper</button>}</footer></div>}
    </div>
  );
}
