import type { Entry } from "./codeApi";

export const clock = (at: Date) => (at.toDateString() === new Date().toDateString() ? "" : `${at.toLocaleDateString([], { weekday: "long" })} `) + "at " + at.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
export const clockOf = (secs: number) => clock(new Date(secs * 1000));

export const LIMITS = {
  quota: (who: string) => `${who} has used up what your plan allows for now.`,
  rate_limit: (who: string) => `${who} asked to slow down.`,
  auth: (who: string) => `${who} needs you to sign in again.`,
  balance: (who: string) => `${who} has no balance left.`,
};

export function resetWords(limit: NonNullable<Entry["limit"]>, at: string): string {
  if (limit.when) return `It is back ${clockOf(limit.when)}.`;
  if (limit.reset) return `It is back ${/^\d/.test(limit.reset) ? "at " : ""}${limit.reset}.`;
  if (!limit.after) return "";
  const when = new Date(new Date(at).getTime() + limit.after * 1000);
  return `It is back at ${when.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}.`;
}
