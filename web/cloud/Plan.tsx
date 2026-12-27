import { useState } from "react";
import type { TaskmasterClient } from "../../mobile/src/transport/client";
import { DAYS, cronOf, shortName, usualTime } from "../src/next/room/again";
import { formatNextTime } from "../src/next/store/humanize";
import { Sheet } from "./Sheet";
import { touch } from "./feel";

/** Turns work that went well into work done by itself: what, on which days, at what time. */
export function Plan({ client, bot, task, askedAt, online, close, saved }: {
  client: TaskmasterClient;
  bot: { id: string; name: string };
  task: string;
  askedAt: number;
  online: boolean;
  close: () => void;
  saved: (words: string) => void;
}) {
  const [what, setWhat] = useState(task);
  const [days, setDays] = useState("*");
  const [time, setTime] = useState(() => usualTime(askedAt));
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState("");
  const schedule = cronOf(days, time);
  return (
    <Sheet title="Make it a routine" close={close}>
      <form
        className="ph-new"
        onSubmit={async (e) => {
          e.preventDefault();
          if (!schedule || !what.trim() || busy) return;
          setBusy(true);
          setProblem("");
          try {
            const { next_run_at } = await client.createRoutine({ bot_id: bot.id, name: shortName(what), schedule, prompt: what.trim() });
            touch("good");
            saved(bot.name + " will do this " + (formatNextTime(next_run_at) ? "next " + formatNextTime(next_run_at) : "on time"));
          } catch (err) {
            setProblem(err instanceof Error && err.message ? err.message : "Couldn’t save the routine. Try again.");
            setBusy(false);
          }
        }}
      >
        <div className="ph-when">
          <select aria-label="Days" value={days} onChange={(e) => setDays(e.target.value)}>
            {DAYS.map((d) => <option key={d.value} value={d.value}>{d.label}</option>)}
          </select>
          <input type="time" aria-label="Time" required value={time} onChange={(e) => setTime(e.target.value)} />
        </div>
        <label htmlFor="ph-plan">What {bot.name} does each time</label>
        <textarea id="ph-plan" rows={3} value={what} onChange={(e) => setWhat(e.target.value)} />
        {problem && <p role="alert" className="cloud-error">{problem}</p>}
        <button className="cloud-primary" disabled={!online || busy || !schedule || !what.trim()}>{busy ? "Saving…" : "Save routine"}</button>
      </form>
    </Sheet>
  );
}
