import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { api } from "../../api";
import { store } from "../store/clientStore";
import { formatNextTime } from "../store/humanize";
import { go } from "../store/router";
import { Select } from "../ui/Select";
import { cronOf, DAYS, shortName, usualTime } from "./again";

/** Turns work that went well into a promise: what, on which days, at what time. */
export function RoutineForm({ botId, botName, task, askedAt, onClose }: { botId: string; botName: string; task: string; askedAt: number; onClose: () => void }) {
  const [what, setWhat] = useState(task);
  const [days, setDays] = useState("*");
  const [time, setTime] = useState(() => usualTime(askedAt));
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [made, setMade] = useState<{ id: string; next: string } | null>(null);
  const id = useId();
  const formRef = useRef<HTMLFormElement>(null);

  useEffect(() => {
    formRef.current?.scrollIntoView({ block: "nearest" });
    formRef.current?.querySelector<HTMLElement>("button.tm-select")?.focus({ preventScroll: true });
  }, []);

  const save = async (e: FormEvent) => {
    e.preventDefault();
    const schedule = cronOf(days, time);
    if (!what.trim() || !schedule || busy) return;
    setBusy(true);
    setProblem(null);
    try {
      const { default_routine_mode } = await api.computerSettings();
      const routine = await api.upsertComputerRoutine({ name: shortName(what), kind: "cron", schedule, prompt: what.trim(), bot_id: botId, mode: default_routine_mode });
      void store.refreshRoutines();
      setMade({ id: routine.id, next: formatNextTime(routine.next_run_at) });
    } catch (err) {
      setProblem(err instanceof Error && err.message ? err.message : "Couldn’t save the routine. Try again.");
    } finally {
      setBusy(false);
    }
  };

  if (made) {
    return (
      <p className="tm-routine-made" role="status" data-testid="routine-made">
        <span>{botName} will do this {made.next ? `next ${made.next}` : "on time"}.</span>
        <button type="button" className="tm-btn-text" onClick={() => go(`/promises?id=${encodeURIComponent(made.id)}`)}>See it in Promises</button>
      </p>
    );
  }

  return (
    <form
      ref={formRef}
      className="tm-routine-form"
      onSubmit={(e) => void save(e)}
      onKeyDown={(e) => {
        if (e.key !== "Escape" || e.defaultPrevented) return;
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }}
      data-testid="routine-form"
    >
      <div className="tm-routine-when">
        <Select aria-label="Days" value={days} options={DAYS} onChange={setDays} className="tm-select" />
        <span>at</span>
        <input type="time" className="tm-input" aria-label="Time" value={time} required onChange={(e) => setTime(e.target.value)} />
      </div>
      <label htmlFor={`${id}-what`}>What {botName} does each time</label>
      <textarea id={`${id}-what`} className="tm-textarea" rows={Math.min(6, Math.max(2, Math.ceil(what.length / 70)))} value={what} onChange={(e) => setWhat(e.target.value)} />
      {problem && <p className="tm-routine-problem" role="alert">{problem}</p>}
      <div className="tm-routine-actions">
        <button type="submit" className="tm-btn-accent" disabled={busy || !what.trim() || !time}>{busy ? "Saving…" : "Promise it"}</button>
        <button type="button" className="tm-btn-text" onClick={onClose}>Cancel</button>
      </div>
    </form>
  );
}
