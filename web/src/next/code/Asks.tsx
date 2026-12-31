import { useEffect, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { ArrowLeft, Check } from "lucide-react";
import { code, type Answered, type Ask, type Question } from "./codeApi";
import { complain } from "./codeStore";
import { theirTool } from "./threadLog";

const send = (thread: string, ask: Ask, answer: Parameters<typeof code.answer>[2]) => void code.answer(thread, ask.id, answer).catch((e) => complain(e, "The answer did not arrive."));

/** The card may have the keys when nobody is writing. A draft keeps them. */
function useKeys(of: React.RefObject<HTMLElement | null>, at: unknown, mine = false) {
  useEffect(() => {
    if (mine) return of.current?.querySelector<HTMLElement>("[data-first]")?.focus({ preventScroll: true });
    const now = document.activeElement;
    const writes = now instanceof HTMLTextAreaElement || now instanceof HTMLInputElement ? now.value !== "" : now !== document.body && !of.current?.contains(now);
    if (!writes) of.current?.querySelector<HTMLElement>("[data-first]")?.focus({ preventScroll: true });
  }, [of, at]); // eslint-disable-line react-hooks/exhaustive-deps
}

/** What an agent waits for: a yes to a command, or answers to its questions. */
export function AskCard({ thread, ask, who }: { thread: string; ask: Ask; who: string }) {
  return ask.questions ? <Questions thread={thread} ask={ask} questions={ask.questions} who={who} /> : <Permission thread={thread} ask={ask} who={who} />;
}

/** What a tool gets, a line for each thing. */
const given = (input: unknown) => (input && typeof input === "object" ? Object.entries(input).map(([k, v]) => `${k}: ${typeof v === "string" ? v : JSON.stringify(v)}`).join("\n") : "");

function Permission({ thread, ask, who }: { thread: string; ask: Ask; who: string }) {
  const box = useRef<HTMLFormElement>(null);
  const [why, setWhy] = useState("");
  useKeys(box, ask.id);
  const theirs = theirTool(ask.tool);
  const shown = ask.command ?? ask.url ?? (theirs ? given(ask.with) : (ask.paths ?? []).join("\n"));
  return (
    <form ref={box} className="tm-code-ask" role="alertdialog" aria-label={`${who} asks`} data-testid="code-ask" onSubmit={(e: FormEvent) => { e.preventDefault(); if (why.trim()) send(thread, ask, { yes: false, why: why.trim() }); }}>
      <p>{who} wants to {ask.command ? "run" : ask.url ? "open" : theirs ? <>use <b>{theirs.tool}</b> of {theirs.server}</> : `use ${ask.tool}`}</p>
      {shown && <pre className="tm-mono" tabIndex={0}>{shown}</pre>}
      <div>
        <button type="button" className="tm-btn-accent" data-first onClick={() => send(thread, ask, { yes: true })}>Yes</button>
        <button type="button" className="tm-btn-subtle" onClick={() => send(thread, ask, { yes: true, all: true })}>Yes to all for this message</button>
        {(ask.command || theirs) && <button type="button" className="tm-btn-subtle" data-tip={theirs ? "This tool, in this project, from now on" : "This exact command, in this project, from now on"} onClick={() => send(thread, ask, { yes: true, always: true })}>Always here</button>}
        <button type="button" className="tm-btn-subtle" onClick={() => send(thread, ask, { yes: false })}>No</button>
        <input className="tm-code-instead" value={why} onChange={(e) => setWhy(e.target.value)} placeholder="Or say what to do instead" aria-label="Or say what to do instead" />
        {why.trim() && <button type="submit" className="tm-btn-subtle">Tell it</button>}
      </div>
    </form>
  );
}

/** One question at a time. A single choice goes on by itself, and one can go back until the last is answered. */
function Questions({ thread, ask, questions, who }: { thread: string; ask: Ask; questions: Question[]; who: string }) {
  const box = useRef<HTMLFormElement>(null);
  const [at, setAt] = useState(0);
  const [picked, setPicked] = useState<Record<string, string[]>>({});
  const [own, setOwn] = useState<Record<string, string>>({});
  const q = questions[at]!;
  const mine = picked[q.id] ?? [];
  const words = own[q.id] ?? "";
  const last = at === questions.length - 1;
  const begun = useRef(false);
  useKeys(box, `${ask.id}/${at}`, begun.current);

  const next = (now: string[], text = words) => {
    const all = { ...picked, [q.id]: now };
    const typed = { ...own, [q.id]: text };
    setPicked(all);
    begun.current = true;
    if (!last) return setAt(at + 1);
    const said: Answered[] = questions.map((x) => ({ id: x.id, words: [...(all[x.id] ?? []), ...(typed[x.id]?.trim() ? [x.secret ? typed[x.id]! : typed[x.id]!.trim()] : [])] }));
    send(thread, ask, { yes: true, said });
  };
  const pick = (label: string) => {
    if (q.several) return setPicked({ ...picked, [q.id]: mine.includes(label) ? mine.filter((l) => l !== label) : [...mine, label] });
    // One choice or one's own words, not both.
    setOwn({ ...own, [q.id]: "" });
    next([label], "");
  };
  const can = mine.length > 0 || words.trim().length > 0;
  const number = (e: Pick<globalThis.KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "altKey" | "preventDefault">) => {
    const choice = /^[1-9]$/.test(e.key) && !e.ctrlKey && !e.metaKey && !e.altKey && q.choices[Number(e.key) - 1];
    if (!choice) return false;
    e.preventDefault();
    pick(choice.label);
    return true;
  };
  // Also when a button elsewhere was pressed last, as long as nobody writes. The first card has the keys.
  const numbers = useRef(number);
  numbers.current = number;
  useEffect(() => {
    const press = (e: globalThis.KeyboardEvent) => {
      const at = e.target as HTMLElement;
      if (e.defaultPrevented || box.current?.contains(at) || at.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(at.tagName) || document.querySelector(".tm-code-ask.is-question") !== box.current) return;
      // Before the page takes it for the beginning of a message.
      if (numbers.current(e)) e.stopPropagation();
    };
    window.addEventListener("keydown", press, true);
    return () => window.removeEventListener("keydown", press, true);
  }, []);
  const keys = (e: KeyboardEvent) => {
    const typing = (e.target as Element).tagName === "INPUT";
    if (!typing && number(e)) { e.stopPropagation(); return; }
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const all = [...box.current!.querySelectorAll<HTMLElement>(".tm-code-choice, .tm-code-own")];
    const i = all.indexOf(document.activeElement as HTMLElement);
    e.preventDefault();
    e.stopPropagation();
    all[(i + (e.key === "ArrowDown" ? 1 : -1) + all.length) % all.length]?.focus();
  };
  return (
    <form ref={box} className="tm-code-ask is-question" role="alertdialog" aria-label={`${who} asks`} data-testid="code-question" onKeyDown={keys} onSubmit={(e) => { e.preventDefault(); if (can) next(q.several || !words.trim() ? mine : []); }}>
      <header>
        <p>{q.title || `${who} asks`}</p>
        {questions.length > 1 && <small className="tm-tabular">{at + 1} of {questions.length}</small>}
      </header>
      <div className="tm-code-question" key={q.id}>
        <p id={`q-${ask.id}`}>{q.text}</p>
        {q.choices.length > 0 && (
          <div className="tm-code-choices" role={q.several ? "group" : "radiogroup"} aria-labelledby={`q-${ask.id}`}>
            {q.choices.map((c, i) => (
              <button key={c.label} type="button" className="tm-code-choice" role={q.several ? "checkbox" : "radio"} aria-checked={mine.includes(c.label)} data-first={i === 0 || undefined} onClick={() => pick(c.label)}>
                <kbd aria-hidden>{mine.includes(c.label) ? <Check size={12} strokeWidth={3} /> : i < 9 ? i + 1 : ""}</kbd>
                <span>{c.label}{c.about && <small>{c.about}</small>}</span>
              </button>
            ))}
          </div>
        )}
        {(q.free || q.secret || !q.choices.length) && (
          <input className="tm-code-own" type={q.secret ? "password" : "text"} autoComplete="off" value={words} data-first={!q.choices.length || undefined} placeholder={q.secret ? "Only the agent gets this. It is not kept." : q.choices.length ? "Something else" : "Your answer"} aria-label={q.choices.length ? "Something else" : q.text}
            onChange={(e) => setOwn({ ...own, [q.id]: e.target.value })} />
        )}
      </div>
      <div>
        {at > 0 && <button type="button" className="tm-icon-btn" aria-label="The question before" onClick={() => setAt(at - 1)}><ArrowLeft size={15} aria-hidden /></button>}
        {(q.several || can) && <button type="submit" className="tm-btn-accent" disabled={!can}>{last ? "Answer" : "Next"}</button>}
        <button type="button" className="tm-btn-subtle" onClick={() => send(thread, ask, { yes: false })}>{questions.length > 1 ? "Skip them" : "Skip it"}</button>
      </div>
    </form>
  );
}
