/** Times a person would say, and only those that make sense at this hour. */
export function wakeTimes(now = new Date()): { label: string; at: Date }[] {
  const on = (days: number, hour: number) => new Date(now.getFullYear(), now.getMonth(), now.getDate() + days, hour);
  const monday = ((8 - now.getDay()) % 7) || 7;
  return [
    { label: "In an hour", at: new Date(now.getTime() + 3_600_000) },
    ...(now.getHours() < 16 ? [{ label: "This evening", at: on(0, 18) }] : []),
    // Before four at night, tomorrow is what comes after sleeping.
    { label: "Tomorrow morning", at: on(now.getHours() < 4 ? 0 : 1, 9) },
    ...(monday > 1 ? [{ label: "Next Monday", at: on(monday, 9) }] : []),
  ];
}

export function wakeWords(at: number, now = new Date()): string {
  const when = new Date(at * 1000);
  const time = when.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  const days = Math.round((new Date(when.getFullYear(), when.getMonth(), when.getDate()).getTime() - new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime()) / 86_400_000);
  if (days <= 0) return time;
  return days === 1 ? `tomorrow, ${time}` : `${when.toLocaleDateString([], days < 7 ? { weekday: "long" } : { day: "numeric", month: "short" })}, ${time}`;
}
