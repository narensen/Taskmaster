import type { ComputerSessionSummary } from "../../api";

type Turn = Pick<ComputerSessionSummary, "id" | "bot_id" | "task" | "created_at" | "parent_session_id" | "status" | "origin" | "step_count">;

/** "The ratio needs to be 9:16" puts right what came before it, and is no work of its own. */
const CORRECTS = /^(no|nope|not|but|why|dude)\b|\b(should be|needs to be|has to be|supposed to|instead)\b/i;

/** "yes please", "go on": an answer, which means nothing on its own. */
export function isBareAnswer(task: string): boolean {
  const words = task.trim().split(/\s+/);
  return words.length <= 3 || (words.length <= 6 && /^(yes|yeah|yep|ok|okay|sure|go ahead|do it|no|nope|carry on|continue)\b/i.test(task.trim()));
}

/**
 * The words that asked for this work, so it can be asked for again. A turn that only says "yes do
 * it" is looked up through the turns it answers. Null for talk, unfinished work and what no person asked.
 */
export function askedFor(turn: Turn, all: Turn[] | ReadonlyMap<string, Turn>): string | null {
  if (turn.status !== "done" || turn.step_count < 1 || (turn.origin && turn.origin !== "user")) return null;
  let at: Turn | undefined = turn;
  for (let hops = 0; at && hops < 4; hops++) {
    if (at.origin && at.origin !== "user") return null;
    if (!isBareAnswer(at.task)) return at.parent_session_id && CORRECTS.test(at.task.trim()) ? null : at.task.trim();
    const parent: string | null | undefined = at.parent_session_id;
    at = parent ? (all instanceof Map ? all.get(parent) : (all as Turn[]).find((s) => s.id === parent)) : undefined;
  }
  return null;
}

export const DAYS = [
  { value: "*", label: "Every day" },
  { value: "1-5", label: "Weekdays" },
  { value: "0,6", label: "Weekends" },
  ...["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"].map((d, i) => ({ value: String((i + 1) % 7), label: `Every ${d}` })),
];

/** The time of day the work was asked for, to the nearest quarter: the best first guess. */
export function usualTime(unix: number): string {
  const at = new Date(unix * 1000);
  const quarters = Math.round((at.getHours() * 60 + at.getMinutes()) / 15) % 96;
  return `${String(Math.floor(quarters / 4)).padStart(2, "0")}:${String((quarters % 4) * 15).padStart(2, "0")}`;
}

/** Null when the time is not a time. */
export function cronOf(days: string, time: string): string | null {
  const m = /^([01]?\d|2[0-3]):([0-5]\d)$/.exec(time.trim());
  return m ? `${Number(m[2])} ${Number(m[1])} * * ${days}` : null;
}

/** A name for a list: the first words of what is asked. */
export function shortName(task: string): string {
  const line = task.trim().split("\n")[0]!.replace(/\s+/g, " ");
  if (line.length <= 48) return line;
  const cut = line.slice(0, 48);
  return `${cut.slice(0, cut.lastIndexOf(" ") > 20 ? cut.lastIndexOf(" ") : 48)}…`;
}
