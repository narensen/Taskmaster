/** The last entry that was on the screen in each thread, so that what came later can be marked. */
const KEY = "taskmaster.code.read.v1";
const MOST = 300;
let all: Record<string, number> | null = null;
const known = () => {
  if (!all) try { all = JSON.parse(localStorage.getItem(KEY) ?? "{}") as Record<string, number>; } catch { all = {}; }
  return all!;
};

export const readUpTo = (thread: string): number | null => known()[thread] ?? null;

/** Called when a thread is left, not while it is read. */
export function keepRead(thread: string, n: number) {
  if (n < 0 || known()[thread] === n) return;
  const { [thread]: _, ...rest } = known();
  all = Object.fromEntries([...Object.entries(rest).slice(-MOST), [thread, n]]);
  try { localStorage.setItem(KEY, JSON.stringify(all)); } catch { /* A private window forgets. */ }
}
