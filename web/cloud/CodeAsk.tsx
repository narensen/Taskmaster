import { useState } from "react";
import { ArrowUp, Check } from "lucide-react";
import type { Answered, Ask } from "../src/next/code/codeApi";
import { theirTool } from "../src/next/code/threadLog";

type Answer = { yes?: boolean; all?: boolean; why?: string; said?: Answered[] };

/** What an agent waits for. A command is shown whole, letter for letter, before anybody says yes to it. */
export function CodeAsk({ ask, who, answer }: { ask: Ask; who: string; answer: (a: Answer) => Promise<boolean> }) {
  const [going, setGoing] = useState(false);
  const [at, setAt] = useState(0);
  const [picked, setPicked] = useState<Record<string, string[]>>({});
  const [words, setWords] = useState("");
  const give = async (a: Answer) => { setGoing(true); if (!(await answer(a))) setGoing(false); };
  const q = ask.questions?.[at];
  if (!q) {
    const theirs = theirTool(ask.tool);
    const shown = ask.command ?? ask.url ?? (theirs ? JSON.stringify(ask.with ?? {}, null, 1) : (ask.paths ?? []).join("\n"));
    return (
      <div className="cloud-handoff pc-ask" role="group" aria-label={`${who} asks`}>
        <strong>{who} wants to {ask.command ? "run this" : ask.url ? "open this" : theirs ? `use ${theirs.tool} of ${theirs.server}` : `use ${ask.tool}`}</strong>
        {shown && <pre tabIndex={0}>{shown}</pre>}
        <div className="cloud-actions">
          <button type="button" className="cloud-chip" disabled={going} onClick={() => void give({ yes: true })}>Yes</button>
          <button type="button" className="cloud-chip" disabled={going} onClick={() => void give({ yes: false })}>No</button>
        </div>
        <form className="cloud-inline-reply" onSubmit={(e) => { e.preventDefault(); if (words.trim()) void give({ yes: false, why: words.trim() }); }}>
          <input aria-label="Or say what to do instead" placeholder="Or say what to do instead" value={words} disabled={going} onChange={(e) => setWords(e.target.value)} />
          {words.trim() && <button type="submit" className="cloud-send" disabled={going} aria-label="Send"><ArrowUp size={18} /></button>}
        </form>
      </div>
    );
  }
  const all = ask.questions!;
  const last = at === all.length - 1;
  const mine = picked[q.id] ?? [];
  const next = (now: string[]) => {
    const kept = { ...picked, [q.id]: now };
    setPicked(kept);
    setWords("");
    if (!last) return setAt(at + 1);
    void give({ yes: true, said: all.map((x) => ({ id: x.id, words: kept[x.id] ?? [] })) });
  };
  return (
    <div className="cloud-handoff pc-ask" role="group" aria-label={`${who} asks`}>
      <strong>{q.text}</strong>
      {all.length > 1 && <small>{at + 1} of {all.length}</small>}
      {q.choices.length > 0 && <div className="cloud-actions pc-choices">{q.choices.map((c) => (
        <button type="button" key={c.label} className="cloud-chip" aria-pressed={q.several ? mine.includes(c.label) : undefined} disabled={going}
          onClick={() => (q.several ? setPicked({ ...picked, [q.id]: mine.includes(c.label) ? mine.filter((l) => l !== c.label) : [...mine, c.label] }) : next([c.label]))}>
          <span>{c.label}{c.about && <small>{c.about}</small>}</span>{mine.includes(c.label) && <Check size={16} aria-hidden />}
        </button>
      ))}</div>}
      {q.secret ? <p>This one is a secret. Answer it in Code on your computer.</p> : (q.free || !q.choices.length) && (
        <form className="cloud-inline-reply" onSubmit={(e) => { e.preventDefault(); if (words.trim()) next([...(q.several ? mine : []), words.trim()]); }}>
          <input aria-label={q.choices.length ? "Something else" : "Your answer"} placeholder={q.choices.length ? "Something else" : "Your answer"} value={words} disabled={going} onChange={(e) => setWords(e.target.value)} />
          {words.trim() && <button type="submit" className="cloud-send" disabled={going} aria-label="Send"><ArrowUp size={18} /></button>}
        </form>
      )}
      <div className="pc-ask-foot">
        {q.several && mine.length > 0 && !words.trim() && <button type="button" className="cloud-primary" disabled={going} onClick={() => next(mine)}>{last ? "Answer" : "Next"}</button>}
        <button type="button" className="ph-quiet" disabled={going} onClick={() => void give({ yes: false })}>Skip</button>
      </div>
    </div>
  );
}
