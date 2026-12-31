import { useState } from "react";
import { Check, ChevronRight, X } from "lucide-react";
import { providerName } from "../../providers/logos";
import { code, type CodeThread, type Entry } from "./codeApi";
import { complain } from "./codeStore";
import { shortCount } from "./threadLog";

/** The agent's own list of what is to do. Folded, it says what it does now and how far it is. */
export function Plan({ entry, live }: { entry: Entry; live: boolean }) {
  const [open, setOpen] = useState(false);
  const steps = entry.steps ?? [];
  if (!steps.length) return null;
  const done = steps.filter((s) => s.state === "done").length;
  const now = steps.find((s) => s.state === "doing") ?? steps.find((s) => s.state === "waiting");
  return (
    <div className="tm-code-plan" data-live={live || undefined} data-testid="code-plan">
      <button type="button" className="tm-code-plan-head" aria-expanded={open} onClick={() => setOpen(!open)}>
        <svg viewBox="0 0 20 20" width={18} height={18} aria-hidden><circle cx={10} cy={10} r={7.5} /><circle cx={10} cy={10} r={7.5} pathLength={1} strokeDasharray={`${done / steps.length} 1`} /></svg>
        <span>{now ? (live ? now.text : `Not done: ${now.text}`) : "All of its list is done"}</span>
        <small className="tm-tabular">{done} of {steps.length}</small>
        <ChevronRight size={13} className="tm-code-turnable" aria-hidden />
      </button>
      {open && <ol>{steps.map((s, i) => <li key={`${i}${s.text}`} data-state={s.state}><i aria-hidden>{s.state === "done" && <Check size={11} strokeWidth={3} />}</i>{s.text}<span className="sr-only">{s.state === "done" ? ", done" : s.state === "doing" ? ", now" : ""}</span></li>)}</ol>}
    </div>
  );
}

const percent = (t: CodeThread) => (t.context?.window ? Math.min(100, Math.round((t.context.used / t.context.window) * 100)) : null);

/** How full the engine's memory of this conversation is. Pressing it makes it shorter, where the engine can. */
export function Memory({ thread, can, onCompact }: { thread: CodeThread; can: boolean; onCompact: () => void }) {
  const full = percent(thread);
  if (full === null) return null;
  const words = `${full}% of its memory is used, ${shortCount(thread.context!.used)} of ${shortCount(thread.context!.window!)} tokens`;
  return (
    <button type="button" className="tm-code-memory" data-full={full >= 85 || undefined} data-tip={can ? `${words}. Press to make it shorter` : words} aria-label={can ? `${words}. Make it shorter` : words} aria-disabled={!can} onClick={() => can && onCompact()} data-testid="code-memory">
      <svg viewBox="0 0 20 20" width={18} height={18} aria-hidden><circle cx={10} cy={10} r={7.5} /><circle cx={10} cy={10} r={7.5} pathLength={1} strokeDasharray={`${full / 100} 1`} /></svg>
      {full >= 60 && <span className="tm-tabular">{full}%</span>}
    </button>
  );
}

/** "at 6:30 PM", or "Friday at 6:30 PM" when that is not today. */
const clock = (at: Date) => (at.toDateString() === new Date().toDateString() ? "" : `${at.toLocaleDateString([], { weekday: "long" })} `) + "at " + at.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
export const clockOf = (secs: number) => clock(new Date(secs * 1000));

/** Said once there is little left, before it runs out in the middle of something. */
export function Left({ thread }: { thread: CodeThread }) {
  const [gone, setGone] = useState(false);
  const l = thread.limits;
  if (!l || gone) return null;
  const week = (l.window_7d_pct ?? 0) >= (l.window_5h_pct ?? 0);
  const pct = Math.round((week ? l.window_7d_pct : l.window_5h_pct) ?? 0);
  if (pct < 80) return null;
  const reset = week ? l.reset_7d : l.reset_5h;
  const at = !reset ? NaN : /^\d{9,}$/.test(reset) ? Number(reset) * 1000 : Date.parse(reset);
  return (
    <p className="tm-code-left" role="status" data-testid="code-left">
      {pct}% of what your plan with {providerName(thread.engine)} allows {week ? "this week" : "for five hours"} is used.{reset && ` It begins anew ${Number.isNaN(at) ? reset : clock(new Date(at))}.`}
      <button type="button" className="tm-icon-btn" aria-label="Hide this" onClick={() => setGone(true)}><X size={12} aria-hidden /></button>
    </p>
  );
}

/** Go on when the limit is over, without the person. */
export function Later({ thread, when }: { thread: CodeThread; when?: number | null }) {
  const set = (on: boolean) => void code.later(thread.id, on).catch((e) => complain(e, "That could not be saved."));
  if (thread.later) return <p className="tm-code-later">Goes on by itself {clockOf(thread.later)}. <button type="button" className="tm-btn-text" onClick={() => set(false)}>Do not</button></p>;
  return when && when * 1000 > Date.now() ? <button type="button" className="tm-btn-subtle" onClick={() => set(true)}>Go on {clockOf(when)}</button> : null;
}
